package com.dianping.cat.server.report;

import com.dianping.cat.server.codec.MessageTree;
import com.dianping.cat.server.config.CatProperties;
import com.fasterxml.jackson.databind.JsonNode;
import com.fasterxml.jackson.databind.ObjectMapper;
import org.junit.jupiter.api.BeforeEach;
import org.junit.jupiter.api.Test;
import org.mockito.AdditionalAnswers;
import org.mockito.Mockito;
import org.springframework.beans.factory.annotation.Autowired;
import org.springframework.boot.test.context.SpringBootTest;
import org.springframework.test.context.ActiveProfiles;

import java.time.Instant;
import java.time.LocalDateTime;
import java.time.ZoneId;
import java.time.temporal.ChronoUnit;

import static com.dianping.cat.server.TestTrees.id;
import static com.dianping.cat.server.TestTrees.leaf;
import static com.dianping.cat.server.TestTrees.transaction;
import static com.dianping.cat.server.TestTrees.tree;
import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertTrue;

@SpringBootTest
@ActiveProfiles("test")
class ReportServiceTest {
	@Autowired
	private HourlyReportMapper mapper;
	@Autowired
	private ObjectMapper objectMapper;
	private final CatProperties properties = new CatProperties();
	private final long now = System.currentTimeMillis();
	private ReportAggregator aggregator;
	private ReportService service;

	@BeforeEach
	void setUp() {
		mapper.delete(null);
		restart();
	}

	private void restart() {
		aggregator = new ReportAggregator(properties);
		service = new ReportService(aggregator, mapper, objectMapper);
	}

	@Test
	void countClientAggregatedData() {
		aggregator.analyze(tree("batch", id("batch", now, 1), transaction(now, "System", "EventAggregator", "0", "", 143, leaf('E', now, "Biz", "standalone", "0", "@57;3"))));
		aggregator.analyze(tree("batch", id("batch", now, 2), transaction(now, "System", "TransactionAggregator", "0", "", 516, transaction(now, "S", "t", "0", "@900;10;2600;1,898|1500,2;", 3))));
		aggregator.analyze(tree("batch", id("batch", now, 3), transaction(now, "S", "t", "0", "@not;a;batch", 7000)));
		JsonNode event = item("event", "batch", now, "standalone");
		assertEquals(57, event.path("count").asLong());
		assertEquals(3, event.path("failCount").asLong());
		JsonNode transaction = item("transaction", "batch", now, "t");
		assertEquals(901, transaction.path("count").asLong());
		assertEquals(10, transaction.path("failCount").asLong());
		assertEquals(2607, transaction.path("sum").asLong());
		assertEquals(1, transaction.path("min").asLong());
		assertEquals(1500, transaction.path("max").asLong());
		assertEquals(id("batch", now, 3), transaction.path("sampleMessageId").asText());
		assertEquals(3, item("problem", "batch", now, "standalone").path("count").asLong());
		assertEquals(10, problem("batch", "failure").path("count").asLong());
		assertEquals(2, problem("batch", "long").path("count").asLong());
	}

	@Test
	void keepCurrentHourAfterRestart() {
		aggregator.analyze(sample("restart", now, 1));
		service.flush();
		restart();
		aggregator.analyze(sample("restart", now, 2));
		assertEquals(2, item("transaction", "restart", now, "/x").path("count").asLong());
		service.flush();
		service.flush();
		restart();
		JsonNode stored = item("transaction", "restart", now, "/x");
		assertEquals(2, stored.path("count").asLong());
		assertEquals(3, stored.path("sum").asLong());
		assertEquals(1, stored.path("min").asLong());
		assertEquals(2, stored.path("max").asLong());
		assertEquals(2, item("event", "restart", now, "E1").path("count").asLong());
		assertEquals(2, problem("restart", "failure").path("messageIds").size());
		assertEquals(1, view("heartbeat", "restart", now).path("items").size());
	}

	@Test
	void keepClosedHourWhenLateMessageArrives() {
		long lastHour = now - 3600_000L;
		HourlyReport old = new HourlyReport();
		old.setName("transaction");
		old.setDomain("late");
		old.setIp("");
		old.setPeriod(period(lastHour));
		old.setContent("{\"domain\":\"late\",\"ips\":[\"10.0.0.9\"],\"items\":[{\"type\":\"URL\",\"name\":\"/x\",\"count\":9,\"failCount\":1,\"failPercent\":11.1,\"min\":1,\"max\":5,\"avg\":2,\"sum\":18,\"sampleMessageId\":\"a\"}]}");
		mapper.insert(old);
		aggregator.analyze(sample("late", lastHour, 1));
		service.flush();
		restart();
		JsonNode item = item("transaction", "late", lastHour, "/x");
		assertEquals(10, item.path("count").asLong());
		assertEquals(19, item.path("sum").asLong());
		assertEquals(5, item.path("max").asLong());
		assertEquals(2, view("transaction", "late", lastHour).path("ips").size());
	}

	@Test
	void oversizedDomainDoesNotBlockOthers() {
		aggregator.analyze(sample(" " + "L".repeat(200), now, 1));
		for (int i = 0; i < 20; i++) {
			aggregator.analyze(sample("other-" + i, now, 1));
		}
		try {
			service.flush();
		} catch (IllegalStateException ignored) {
		}
		restart();
		assertEquals(21, service.domains(period(now)).size());
		assertTrue(service.domains(period(now)).contains("L".repeat(128)));
	}

	@Test
	void doNotRewriteUnchangedHours() {
		HourlyReportMapper counting = Mockito.mock(HourlyReportMapper.class, AdditionalAnswers.delegatesTo(mapper));
		service = new ReportService(aggregator, counting, objectMapper);
		aggregator.analyze(sample("idle", now, 1));
		service.flush();
		Mockito.clearInvocations(counting);
		service.flush();
		Mockito.verifyNoInteractions(counting);
		aggregator.analyze(sample("idle", now, 2));
		service.flush();
		assertTrue(Mockito.mockingDetails(counting).getInvocations().size() > 0);
	}

	@Test
	void reportBusinessMetrics() {
		aggregator.analyze(tree("metric", id("metric", now, 1), transaction(now, "System", "MetricAggregator", "0", "", 0, leaf('M', now, "", "m.count", "C", "10"), leaf('M', now, "", "m.dur", "S,C", "1,152"), leaf('M', now, "", "order.tag", "TC", "2,2,city=台北,ch=app"), leaf('M', now, "", "order.tagtime", "TD", "1,7,city=台北"), leaf('M', now, "", "queue", "L", "8"), leaf('M', now, "", "bad", "C", "x"))));
		service.flush();
		restart();
		aggregator.analyze(tree("metric", id("metric", now, 2), leaf('M', now, "", "m.count", "C", "5")));
		aggregator.analyze(tree("metric", id("metric", now, 3), leaf('M', now, "", "m.dur", "T", "48")));
		aggregator.analyze(tree("metric", id("metric", now, 4), leaf('M', now, "", "queue", "L", "3")));
		service.flush();
		restart();
		assertEquals(15, item("business", "metric", now, "m.count").path("count").asLong());
		JsonNode duration = item("business", "metric", now, "m.dur");
		assertEquals("duration", duration.path("kind").asText());
		assertEquals(2, duration.path("count").asLong());
		assertEquals(200, duration.path("sum").asDouble());
		assertEquals(100, duration.path("avg").asDouble());
		assertEquals("city=台北,ch=app", item("business", "metric", now, "order.tag").path("tags").asText());
		assertEquals(7, item("business", "metric", now, "order.tagtime").path("sum").asDouble());
		assertEquals(3, item("business", "metric", now, "queue").path("count").asLong());
		assertEquals(5, view("business", "metric", now).path("items").size());
	}

	@Test
	void evictFinishedHourAndMergeLateMessage() {
		long lastHour = now - 3600_000L;
		aggregator.analyze(sample("evict", lastHour, 1));
		aggregator.analyze(sample("evict", now, 1));
		aggregator.evict(period(now), now + 3600_000L);
		assertEquals(2, aggregator.snapshot().size());
		service.flush();
		assertEquals(2, aggregator.snapshot().size());
		aggregator.evict(period(now), System.currentTimeMillis() + 1);
		assertEquals(1, aggregator.snapshot().size());
		aggregator.analyze(sample("evict", lastHour, 2));
		service.flush();
		restart();
		assertEquals(2, item("transaction", "evict", lastHour, "/x").path("count").asLong());
	}

	private MessageTree sample(String domain, long timestamp, int index) {
		return tree(domain, id("d", timestamp, index), transaction(timestamp, "URL", "/x", "ERR", "", index * 1000L, leaf('E', timestamp, "Event", "E1", "0", ""), leaf('H', timestamp, "Heartbeat", "10.0.0.1", "0", "<status/>")));
	}

	private JsonNode problem(String domain, String status) {
		for (JsonNode item : view("problem", domain, now).path("items")) {
			if (status.equals(item.path("status").asText())) {
				return item;
			}
		}
		throw new AssertionError("No problem " + status);
	}

	private JsonNode item(String report, String domain, long timestamp, String name) {
		for (JsonNode item : view(report, domain, timestamp).path("items")) {
			if (name.equals(item.path("name").asText())) {
				return item;
			}
		}
		throw new AssertionError("No " + report + " item " + name);
	}

	private JsonNode view(String report, String domain, long timestamp) {
		return objectMapper.valueToTree(service.query(report, domain, period(timestamp)));
	}

	private LocalDateTime period(long timestamp) {
		return LocalDateTime.ofInstant(Instant.ofEpochMilli(timestamp), ZoneId.systemDefault()).truncatedTo(ChronoUnit.HOURS);
	}
}
