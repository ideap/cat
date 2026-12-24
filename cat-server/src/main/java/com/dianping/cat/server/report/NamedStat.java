package com.dianping.cat.server.report;

import lombok.Getter;
import lombok.Setter;

@Getter
@Setter
public class NamedStat {
	private String type;
	private String name;
	private long count;
	private long failCount;
	private long min = Long.MAX_VALUE;
	private long max;
	private long sum;
	private String sampleMessageId;

	public synchronized void add(boolean success, long durationMs, String messageId) {
		count++;
		if (!success) {
			failCount++;
		}
		if (durationMs < min) {
			min = durationMs;
		}
		if (durationMs > max) {
			max = durationMs;
		}
		sum += durationMs;
		if (sampleMessageId == null) {
			sampleMessageId = messageId;
		}
	}

	public long avg() {
		return count == 0 ? 0 : sum / count;
	}

	public double failPercent() {
		return count == 0 ? 0 : failCount * 100.0 / count;
	}
}
