package com.dianping.cat.server.report;

import com.baomidou.mybatisplus.core.conditions.query.LambdaQueryWrapper;
import com.fasterxml.jackson.databind.ObjectMapper;
import org.slf4j.Logger;
import org.slf4j.LoggerFactory;
import org.springframework.stereotype.Service;

import java.sql.SQLTransientConnectionException;
import java.time.LocalDateTime;
import java.time.temporal.ChronoUnit;
import java.util.ArrayList;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;

@Service
public class ReportService {
	private static final Logger log = LoggerFactory.getLogger(ReportService.class);
	private static final List<String> REPORTS = List.of("transaction", "event", "problem", "heartbeat", "business");
	private static final long EVICT_IDLE_MS = 10 * 60_000L;
	private final ReportAggregator aggregator;
	private final HourlyReportMapper mapper;
	private final ObjectMapper objectMapper;

	public ReportService(ReportAggregator aggregator, HourlyReportMapper mapper, ObjectMapper objectMapper) {
		this.aggregator = aggregator;
		this.mapper = mapper;
		this.objectMapper = objectMapper;
	}

	/**
	 * 只写有变化的小时。单个应用失败不影响其他应用，留到下一轮重试。
	 */
	public synchronized void flush() {
		for (ReportAggregator.DomainHour hour : aggregator.snapshot()) {
			try {
				save(hour);
			} catch (Exception e) {
				log.error("Flush report failed, domain {}, period {}", hour.domain, hour.period, e);
				if (isDatabaseDown(e)) {
					return;
				}
			}
		}
		aggregator.evict(LocalDateTime.now().truncatedTo(ChronoUnit.HOURS), System.currentTimeMillis() - EVICT_IDLE_MS);
	}

	public Map<String, Object> query(String name, String domain, LocalDateTime period) {
		LocalDateTime hour = period.truncatedTo(ChronoUnit.HOURS);
		ReportAggregator.DomainHour live = aggregator.current(domain, hour);
		if (live != null) {
			try {
				mergeBase(live);
			} catch (Exception e) {
				log.warn("Load stored report failed, only live data is returned, domain {}, period {}: {}", domain, hour, e.getMessage());
			}
			synchronized (live) {
				return live.view(name, false);
			}
		}
		ReportAggregator.DomainHour stored = new ReportAggregator.DomainHour(domain, hour);
		HourlyReport report = mapper.selectOne(new LambdaQueryWrapper<HourlyReport>().eq(HourlyReport::getName, name).eq(HourlyReport::getDomain, domain).eq(HourlyReport::getIp, "").eq(HourlyReport::getPeriod, hour).last("limit 1"));
		if (report != null) {
			try {
				stored.absorb(name, objectMapper.readTree(report.getContent()));
			} catch (Exception e) {
				throw new IllegalStateException("Invalid report content", e);
			}
		}
		return stored.view(name, false);
	}

	public List<String> domains(LocalDateTime period) {
		LocalDateTime hour = period.truncatedTo(ChronoUnit.HOURS);
		List<String> domains = new ArrayList<>(aggregator.domains(hour));
		List<HourlyReport> stored = mapper.selectList(new LambdaQueryWrapper<HourlyReport>().eq(HourlyReport::getPeriod, hour).eq(HourlyReport::getIp, "").select(HourlyReport::getDomain));
		for (HourlyReport report : stored) {
			if (!domains.contains(report.getDomain())) {
				domains.add(report.getDomain());
			}
		}
		domains.sort(String::compareTo);
		return domains;
	}

	private void save(ReportAggregator.DomainHour hour) throws Exception {
		synchronized (hour) {
			if (!hour.dirty()) {
				return;
			}
		}
		mergeBase(hour);
		Map<String, String> contents = new LinkedHashMap<>();
		long version;
		synchronized (hour) {
			version = hour.version();
			for (String name : REPORTS) {
				Map<String, Object> view = hour.view(name, true);
				if ("transaction".equals(name) || !((List<?>) view.get("items")).isEmpty()) {
					contents.put(name, objectMapper.writeValueAsString(view));
				}
			}
		}
		contents.forEach((name, content) -> save(hour, name, content));
		synchronized (hour) {
			hour.flushed(version);
		}
	}

	private void save(ReportAggregator.DomainHour hour, String name, String content) {
		HourlyReport existing = mapper.selectOne(new LambdaQueryWrapper<HourlyReport>().eq(HourlyReport::getName, name).eq(HourlyReport::getDomain, hour.domain).eq(HourlyReport::getIp, "").eq(HourlyReport::getPeriod, hour.period).last("limit 1"));
		if (existing == null) {
			HourlyReport report = new HourlyReport();
			report.setName(name);
			report.setDomain(hour.domain);
			report.setIp("");
			report.setPeriod(hour.period);
			report.setContent(content);
			mapper.insert(report);
		} else {
			existing.setContent(content);
			mapper.updateById(existing);
		}
	}

	/**
	 * 重启或移出内存后，数据库里可能已有这个小时的数据。必须先合并一次，否则整行覆盖会丢数据。
	 */
	private void mergeBase(ReportAggregator.DomainHour hour) {
		synchronized (hour) {
			if (hour.baseMerged()) {
				return;
			}
		}
		List<HourlyReport> reports = mapper.selectList(new LambdaQueryWrapper<HourlyReport>().eq(HourlyReport::getDomain, hour.domain).eq(HourlyReport::getIp, "").eq(HourlyReport::getPeriod, hour.period));
		synchronized (hour) {
			if (hour.baseMerged()) {
				return;
			}
			for (HourlyReport report : reports) {
				try {
					hour.absorb(report.getName(), objectMapper.readTree(report.getContent()));
				} catch (Exception e) {
					log.error("Skip invalid stored report {}, domain {}, period {}", report.getName(), hour.domain, hour.period, e);
				}
			}
			hour.markBaseMerged();
		}
	}

	private boolean isDatabaseDown(Throwable e) {
		for (Throwable cause = e; cause != null; cause = cause.getCause()) {
			if (cause instanceof SQLTransientConnectionException) {
				return true;
			}
		}
		return false;
	}
}
