package com.dianping.cat.server.report;

import com.dianping.cat.server.codec.Message;
import com.dianping.cat.server.codec.MessageTree;
import com.dianping.cat.server.config.CatProperties;
import org.springframework.stereotype.Component;

import java.time.Instant;
import java.time.LocalDateTime;
import java.time.ZoneId;
import java.time.temporal.ChronoUnit;
import java.util.ArrayList;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.concurrent.ConcurrentHashMap;

@Component
public class ReportAggregator {
	private final CatProperties properties;
	private final Map<String, DomainHour> hours = new ConcurrentHashMap<>();

	public ReportAggregator(CatProperties properties) {
		this.properties = properties;
	}

	public void analyze(MessageTree tree) {
		String domain = tree.getDomain() == null || tree.getDomain().isBlank() ? "unknown" : tree.getDomain();
		LocalDateTime period = periodOf(tree);
		DomainHour hour = hours.computeIfAbsent(key(domain, period), ignored -> new DomainHour(domain, period));
		hour.touch(tree.getIpAddress());
		walk(tree.getMessage(), tree, hour);
		if (tree.getMessage() == null && tree.getMetrics() != null) {
			tree.getMetrics().forEach(metric -> hour.event("Metric", metric.getName() == null ? "" : metric.getName(), true, tree.getMessageId()));
		}
	}

	public List<DomainHour> snapshot() {
		return new ArrayList<>(hours.values());
	}

	public DomainHour current(String domain, LocalDateTime period) {
		return hours.get(key(domain, period));
	}

	public List<String> domains(LocalDateTime period) {
		List<String> domains = new ArrayList<>();
		for (DomainHour hour : hours.values()) {
			if (hour.period.equals(period) && !domains.contains(hour.domain)) {
				domains.add(hour.domain);
			}
		}
		return domains;
	}

	private void walk(Message message, MessageTree tree, DomainHour hour) {
		if (message == null) {
			return;
		}
		String kind = message.getKind();
		if ("transaction".equals(kind)) {
			hour.transaction(message, tree.getMessageId());
			if (!message.success()) {
				hour.problem("failure", message.getType(), message.getName(), tree.getMessageId());
			}
			if (message.durationMillis() >= properties.getLongTransactionMs()) {
				hour.problem("long", message.getType(), message.getName(), tree.getMessageId());
			}
		} else if ("event".equals(kind)) {
			hour.event(message.getType(), message.getName(), message.success(), tree.getMessageId());
			if (!message.success() || "Exception".equals(message.getType()) || "Error".equals(message.getType())) {
				hour.problem(message.getType(), message.getType(), message.getName(), tree.getMessageId());
			}
		} else if ("heartbeat".equals(kind)) {
			hour.heartbeat(tree.getIpAddress(), message);
		}
		for (Message child : message.getChildren()) {
			walk(child, tree, hour);
		}
	}

	private LocalDateTime periodOf(MessageTree tree) {
		long ts = System.currentTimeMillis();
		if (tree.getMessage() != null && tree.getMessage().getTimestamp() > 0) {
			ts = tree.getMessage().getTimestamp();
		} else if (tree.getMetrics() != null && !tree.getMetrics().isEmpty() && tree.getMetrics().get(0).getTimestamp() > 0) {
			ts = tree.getMetrics().get(0).getTimestamp();
		}
		return LocalDateTime.ofInstant(Instant.ofEpochMilli(ts), ZoneId.systemDefault()).truncatedTo(ChronoUnit.HOURS);
	}

	private String key(String domain, LocalDateTime period) {
		return domain + "@" + period;
	}

	public static class DomainHour {
		public final String domain;
		public final LocalDateTime period;
		public final Map<String, NamedStat> transactions = new ConcurrentHashMap<>();
		public final Map<String, NamedStat> events = new ConcurrentHashMap<>();
		public final Map<String, ProblemStat> problems = new ConcurrentHashMap<>();
		public final Map<String, HeartbeatStat> heartbeats = new ConcurrentHashMap<>();
		public final Map<String, Boolean> ips = new ConcurrentHashMap<>();

		public DomainHour(String domain, LocalDateTime period) {
			this.domain = domain;
			this.period = period;
		}

		public void touch(String ip) {
			if (ip != null && !ip.isBlank()) {
				ips.put(ip, Boolean.TRUE);
			}
		}

		public void transaction(Message message, String messageId) {
			transactions.computeIfAbsent(statKey(message.getType(), message.getName()), ignored -> named(message)).add(message.success(), message.durationMillis(), messageId);
		}

		public void event(String type, String name, boolean success, String messageId) {
			NamedStat stat = events.computeIfAbsent(statKey(type, name), ignored -> {
				NamedStat created = new NamedStat();
				created.setType(type);
				created.setName(name);
				return created;
			});
			stat.add(success, 0, messageId);
		}

		public void problem(String status, String type, String name, String messageId) {
			problems.computeIfAbsent(status + "|" + type + "|" + name, ignored -> {
				ProblemStat created = new ProblemStat();
				created.setStatus(status);
				created.setType(type);
				created.setName(name);
				return created;
			}).add(messageId);
		}

		public void heartbeat(String ip, Message message) {
			HeartbeatStat stat = new HeartbeatStat();
			stat.setIp(ip);
			stat.setType(message.getType());
			stat.setName(message.getName());
			stat.setTimestamp(message.getTimestamp());
			stat.setData(message.getData());
			heartbeats.put(ip == null ? "unknown" : ip, stat);
		}

		public Map<String, Object> transactionView() {
			return namedView(transactions);
		}

		public Map<String, Object> eventView() {
			return namedView(events);
		}

		public Map<String, Object> problemView() {
			Map<String, Object> view = baseView();
			view.put("items", new ArrayList<>(problems.values()));
			return view;
		}

		public Map<String, Object> heartbeatView() {
			Map<String, Object> view = baseView();
			view.put("items", new ArrayList<>(heartbeats.values()));
			return view;
		}

		private Map<String, Object> namedView(Map<String, NamedStat> source) {
			Map<String, Object> view = baseView();
			List<Map<String, Object>> items = new ArrayList<>();
			for (NamedStat stat : source.values()) {
				Map<String, Object> item = new LinkedHashMap<>();
				item.put("type", stat.getType());
				item.put("name", stat.getName());
				item.put("count", stat.getCount());
				item.put("failCount", stat.getFailCount());
				item.put("failPercent", stat.failPercent());
				item.put("min", stat.getMin() == Long.MAX_VALUE ? 0 : stat.getMin());
				item.put("max", stat.getMax());
				item.put("avg", stat.avg());
				item.put("sum", stat.getSum());
				item.put("sampleMessageId", stat.getSampleMessageId());
				items.add(item);
			}
			view.put("items", items);
			return view;
		}

		private Map<String, Object> baseView() {
			Map<String, Object> view = new LinkedHashMap<>();
			view.put("domain", domain);
			view.put("period", period.toString());
			view.put("ips", new ArrayList<>(ips.keySet()));
			return view;
		}

		private NamedStat named(Message message) {
			NamedStat stat = new NamedStat();
			stat.setType(message.getType());
			stat.setName(message.getName());
			return stat;
		}

		private String statKey(String type, String name) {
			return (type == null ? "" : type) + "\t" + (name == null ? "" : name);
		}
	}
}
