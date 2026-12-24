package com.dianping.cat.server.report;

import com.baomidou.mybatisplus.core.conditions.query.LambdaQueryWrapper;
import com.fasterxml.jackson.core.type.TypeReference;
import com.fasterxml.jackson.databind.ObjectMapper;
import org.springframework.stereotype.Service;

import java.time.LocalDateTime;
import java.time.temporal.ChronoUnit;
import java.util.ArrayList;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;

@Service
public class ReportService {
	private final ReportAggregator aggregator;
	private final HourlyReportMapper mapper;
	private final ObjectMapper objectMapper;

	public ReportService(ReportAggregator aggregator, HourlyReportMapper mapper, ObjectMapper objectMapper) {
		this.aggregator = aggregator;
		this.mapper = mapper;
		this.objectMapper = objectMapper;
	}

	public void flush() {
		for (ReportAggregator.DomainHour hour : aggregator.snapshot()) {
			save(hour, "transaction", hour.transactionView());
			save(hour, "event", hour.eventView());
			save(hour, "problem", hour.problemView());
			save(hour, "heartbeat", hour.heartbeatView());
		}
	}

	public Map<String, Object> query(String name, String domain, LocalDateTime period) {
		LocalDateTime hour = period.truncatedTo(ChronoUnit.HOURS);
		ReportAggregator.DomainHour live = aggregator.current(domain, hour);
		if (live != null) {
			return switch (name) {
				case "transaction" -> live.transactionView();
				case "event" -> live.eventView();
				case "problem" -> live.problemView();
				default -> live.heartbeatView();
			};
		}
		HourlyReport stored = mapper.selectOne(new LambdaQueryWrapper<HourlyReport>().eq(HourlyReport::getName, name).eq(HourlyReport::getDomain, domain).eq(HourlyReport::getIp, "").eq(HourlyReport::getPeriod, hour).last("limit 1"));
		if (stored == null) {
			Map<String, Object> empty = new LinkedHashMap<>();
			empty.put("domain", domain);
			empty.put("period", hour.toString());
			empty.put("items", List.of());
			empty.put("ips", List.of());
			return empty;
		}
		try {
			return objectMapper.readValue(stored.getContent(), new TypeReference<>() {
			});
		} catch (Exception e) {
			throw new IllegalStateException("Invalid report content", e);
		}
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

	private void save(ReportAggregator.DomainHour hour, String name, Map<String, Object> view) {
		try {
			String content = objectMapper.writeValueAsString(view);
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
		} catch (Exception e) {
			throw new IllegalStateException("Flush report failed", e);
		}
	}
}
