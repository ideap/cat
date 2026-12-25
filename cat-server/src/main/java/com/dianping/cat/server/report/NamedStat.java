package com.dianping.cat.server.report;

import com.fasterxml.jackson.databind.JsonNode;
import lombok.Getter;
import lombok.Setter;

import java.util.Map;
import java.util.TreeMap;

@Getter
@Setter
public class NamedStat {
	private String type;
	private String name;
	private long count;
	private long failCount;
	private long min = Long.MAX_VALUE;
	private long max;
	private long sumUs;
	private Map<Integer, Long> durations = new TreeMap<>();
	private String sampleMessageId;

	public void add(boolean success, String messageId) {
		count++;
		if (!success) {
			failCount++;
		}
		if (sampleMessageId == null) {
			sampleMessageId = messageId;
		}
	}

	public void addDuration(long durationUs) {
		long durationMs = durationUs / 1000;
		sumUs += durationUs;
		range(durationMs, durationMs);
		durations.merge(bucket(durationMs), 1L, Long::sum);
	}

	public void add(ClientBatch batch) {
		count += batch.count();
		failCount += batch.failCount();
		sumUs += batch.sumMs() * 1000;
		batch.durations().forEach((bucket, size) -> {
			range(bucket, bucket);
			durations.merge(bucket, size, Long::sum);
		});
	}

	public void merge(JsonNode item) {
		long total = item.path("count").asLong();
		if (total > 0) {
			range(item.path("min").asLong(), item.path("max").asLong());
		}
		count += total;
		failCount += item.path("failCount").asLong();
		sumUs += item.path("sumUs").asLong(item.path("sum").asLong() * 1000);
		item.path("durations").fields().forEachRemaining(entry -> durations.merge(Integer.valueOf(entry.getKey()), entry.getValue().asLong(), Long::sum));
		String sample = item.path("sampleMessageId").asText("");
		if (sampleMessageId == null && !sample.isEmpty()) {
			sampleMessageId = sample;
		}
	}

	public long getSum() {
		return sumUs / 1000;
	}

	public long avg() {
		return count == 0 ? 0 : getSum() / count;
	}

	public double failPercent() {
		return count == 0 ? 0 : failCount * 100.0 / count;
	}

	private void range(long low, long high) {
		min = Math.min(min, low);
		max = Math.max(max, high);
	}

	/**
	 * 桶边界与客户端的 DurationComputer 一致。
	 */
	private static int bucket(long ms) {
		if (ms < 1) {
			return 1;
		} else if (ms < 20) {
			return (int) ms;
		} else if (ms < 200) {
			return (int) (ms - ms % 5);
		} else if (ms < 500) {
			return (int) (ms - ms % 20);
		} else if (ms < 2000) {
			return (int) (ms - ms % 50);
		} else if (ms < 20000) {
			return (int) (ms - ms % 500);
		} else if (ms < 1000000) {
			return (int) (ms - ms % 10000);
		} else if (ms > 3600 * 1000) {
			return 3600 * 1000;
		}
		int bucket = 524288;
		while (bucket < ms) {
			bucket <<= 1;
		}
		return bucket;
	}
}
