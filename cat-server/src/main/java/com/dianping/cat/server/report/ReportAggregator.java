package com.dianping.cat.server.report;

import com.dianping.cat.server.codec.Message;
import com.dianping.cat.server.codec.MessageTree;
import com.dianping.cat.server.config.CatProperties;
import com.fasterxml.jackson.databind.JsonNode;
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
	private static final int MAX_DOMAIN_LENGTH = 128;
	private static final int MAX_METRICS = 1000;
	private static final String OTHERS = "OTHERS";
	private final CatProperties properties;
	private final Map<String, DomainHour> hours = new ConcurrentHashMap<>();

	public ReportAggregator(CatProperties properties) {
		this.properties = properties;
	}

	public void analyze(MessageTree tree) {
		String domain = domainOf(tree);
		LocalDateTime period = periodOf(tree);
		while (true) {
			DomainHour hour = hours.computeIfAbsent(key(domain, period), ignored -> new DomainHour(domain, period));
			synchronized (hour) {
				if (!hour.evicted) {
					analyze(tree, hour);
					return;
				}
			}
		}
	}

	private void analyze(MessageTree tree, DomainHour hour) {
		hour.version++;
		hour.lastUpdate = System.currentTimeMillis();
		hour.touch(tree.getIpAddress());
		walk(tree.getMessage(), tree, hour);
		if (tree.getMessage() == null && tree.getMetrics() != null) {
			tree.getMetrics().forEach(metric -> hour.event("Metric", metric.getName() == null ? "" : metric.getName(), true, tree.getMessageId()));
		}
	}

	/**
	 * 移出已结束、已落库且不再更新的小时。之后再来迟到消息会新建状态，落库前先合并数据库里的旧值。
	 */
	public void evict(LocalDateTime currentHour, long idleSince) {
		for (DomainHour hour : hours.values()) {
			synchronized (hour) {
				if (hour.period.isBefore(currentHour) && !hour.dirty() && hour.lastUpdate < idleSince) {
					hour.evicted = true;
					hours.remove(key(hour.domain, hour.period), hour);
				}
			}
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
		ClientBatch batch = "transaction".equals(kind) || "event".equals(kind) ? ClientBatch.parse(message.getData(), "transaction".equals(kind)) : null;
		if (batch != null) {
			batch(message, batch, hour);
		} else if ("transaction".equals(kind)) {
			hour.transaction(message, tree.getMessageId());
			if (!message.success()) {
				hour.problem("failure", message.getType(), message.getName(), 1, tree.getMessageId());
			}
			if (message.durationMillis() >= properties.getLongTransactionMs()) {
				hour.problem("long", message.getType(), message.getName(), 1, tree.getMessageId());
			}
		} else if ("event".equals(kind)) {
			hour.event(message.getType(), message.getName(), message.success(), tree.getMessageId());
			if (!message.success() || "Exception".equals(message.getType()) || "Error".equals(message.getType())) {
				hour.problem(message.getType(), message.getType(), message.getName(), 1, tree.getMessageId());
			}
		} else if ("heartbeat".equals(kind)) {
			hour.heartbeat(tree.getIpAddress(), message);
		} else if ("metric".equals(kind)) {
			MetricStat metric = MetricStat.parse(message);
			if (metric != null) {
				hour.metric(metric, true);
			}
		}
		for (Message child : message.getChildren()) {
			walk(child, tree, hour);
		}
	}

	private void batch(Message message, ClientBatch batch, DomainHour hour) {
		if ("event".equals(message.getKind())) {
			hour.named(hour.events, message.getType(), message.getName()).add(batch);
			hour.problem(message.getType(), message.getType(), message.getName(), batch.failCount(), null);
			return;
		}
		hour.named(hour.transactions, message.getType(), message.getName()).add(batch);
		hour.problem("failure", message.getType(), message.getName(), batch.failCount(), null);
		long slow = batch.durations().entrySet().stream().filter(entry -> entry.getKey() >= properties.getLongTransactionMs()).mapToLong(Map.Entry::getValue).sum();
		hour.problem("long", message.getType(), message.getName(), slow, null);
	}

	private String domainOf(MessageTree tree) {
		String domain = tree.getDomain() == null ? "" : tree.getDomain().strip();
		if (domain.isEmpty()) {
			return "unknown";
		}
		return domain.codePointCount(0, domain.length()) <= MAX_DOMAIN_LENGTH ? domain : domain.substring(0, domain.offsetByCodePoints(0, MAX_DOMAIN_LENGTH));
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

	/**
	 * 所有读写都要先锁住对象本身。
	 */
	public static class DomainHour {
		public final String domain;
		public final LocalDateTime period;
		public final Map<String, NamedStat> transactions = new ConcurrentHashMap<>();
		public final Map<String, NamedStat> events = new ConcurrentHashMap<>();
		public final Map<String, ProblemStat> problems = new ConcurrentHashMap<>();
		public final Map<String, HeartbeatStat> heartbeats = new ConcurrentHashMap<>();
		public final Map<String, MetricStat> metrics = new ConcurrentHashMap<>();
		public final Map<String, Boolean> ips = new ConcurrentHashMap<>();
		private boolean baseMerged;
		private boolean evicted;
		private long version;
		private long flushedVersion;
		private long lastUpdate;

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
			NamedStat stat = named(transactions, message.getType(), message.getName());
			stat.add(message.success(), messageId);
			stat.addDuration(message.getDurationMicros());
		}

		public void event(String type, String name, boolean success, String messageId) {
			named(events, type, name).add(success, messageId);
		}

		public void problem(String status, String type, String name, long count, String messageId) {
			if (count > 0) {
				problemStat(status, type, name).add(count, messageId);
			}
		}

		public void metric(MetricStat metric, boolean newer) {
			String key = statKey(metric.getName(), metric.getTags());
			if (!metrics.containsKey(key) && metrics.size() >= MAX_METRICS) {
				metric.setName(OTHERS);
				metric.setTags("");
				key = statKey(OTHERS, "");
			}
			MetricStat existing = metrics.putIfAbsent(key, metric);
			if (existing != null && (newer || !"latest".equals(metric.getKind()))) {
				existing.add(metric);
			}
		}

		public void heartbeat(String ip, Message message) {
			heartbeats.put(ip == null ? "unknown" : ip, heartbeatStat(ip, message.getType(), message.getName(), message.getTimestamp(), message.getData()));
		}

		public boolean dirty() {
			return version != flushedVersion;
		}

		public long version() {
			return version;
		}

		public void flushed(long version) {
			flushedVersion = version;
		}

		public boolean baseMerged() {
			return baseMerged;
		}

		public void markBaseMerged() {
			baseMerged = true;
		}

		/**
		 * 把数据库里已有的报表合并进来，规则与输出格式对应。
		 */
		public void absorb(String report, JsonNode content) {
			content.path("ips").forEach(ip -> touch(ip.asText()));
			for (JsonNode item : content.path("items")) {
				String type = item.path("type").asText();
				String name = item.path("name").asText();
				switch (report) {
				case "transaction" -> named(transactions, type, name).merge(item);
				case "event" -> named(events, type, name).merge(item);
				case "problem" -> {
					ProblemStat stat = problemStat(item.path("status").asText(), type, name);
					stat.add(item.path("count").asLong(), null);
					item.path("messageIds").forEach(id -> stat.add(0, id.asText()));
				}
				case "heartbeat" -> {
					String ip = item.path("ip").asText("unknown");
					HeartbeatStat current = heartbeats.get(ip);
					if (current == null || current.getTimestamp() < item.path("timestamp").asLong()) {
						heartbeats.put(ip, heartbeatStat(ip, type, name, item.path("timestamp").asLong(), item.path("data").asText()));
					}
				}
				case "business" -> metric(MetricStat.of(item), false);
				default -> {
				}
				}
			}
		}

		/**
		 * stored 为 true 时多输出 sumUs 和 durations，供重启后无损合并，接口不返回。
		 */
		public Map<String, Object> view(String report, boolean stored) {
			Map<String, Object> view = new LinkedHashMap<>();
			view.put("domain", domain);
			view.put("period", period.toString());
			view.put("ips", new ArrayList<>(ips.keySet()));
			view.put("items", switch (report) {
			case "transaction" -> namedItems(transactions, stored);
			case "event" -> namedItems(events, stored);
			case "problem" -> new ArrayList<>(problems.values());
			case "business" -> new ArrayList<>(metrics.values());
			default -> new ArrayList<>(heartbeats.values());
			});
			return view;
		}

		private List<Map<String, Object>> namedItems(Map<String, NamedStat> source, boolean stored) {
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
				item.put("sampleMessageId", stat.getSampleMessageId() == null ? "" : stat.getSampleMessageId());
				if (stored) {
					item.put("sumUs", stat.getSumUs());
					item.put("durations", stat.getDurations());
				}
				items.add(item);
			}
			return items;
		}

		private NamedStat named(Map<String, NamedStat> source, String type, String name) {
			return source.computeIfAbsent(statKey(type, name), ignored -> {
				NamedStat created = new NamedStat();
				created.setType(type);
				created.setName(name);
				return created;
			});
		}

		private ProblemStat problemStat(String status, String type, String name) {
			return problems.computeIfAbsent(status + "|" + type + "|" + name, ignored -> {
				ProblemStat created = new ProblemStat();
				created.setStatus(status);
				created.setType(type);
				created.setName(name);
				return created;
			});
		}

		private HeartbeatStat heartbeatStat(String ip, String type, String name, long timestamp, String data) {
			HeartbeatStat stat = new HeartbeatStat();
			stat.setIp(ip);
			stat.setType(type);
			stat.setName(name);
			stat.setTimestamp(timestamp);
			stat.setData(data);
			return stat;
		}

		private String statKey(String type, String name) {
			return (type == null ? "" : type) + "\t" + (name == null ? "" : name);
		}
	}
}
