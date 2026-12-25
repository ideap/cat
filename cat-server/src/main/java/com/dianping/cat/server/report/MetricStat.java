package com.dianping.cat.server.report;

import com.dianping.cat.server.codec.Message;
import com.fasterxml.jackson.databind.JsonNode;
import lombok.Getter;
import lombok.Setter;

@Getter
@Setter
public class MetricStat {
	private String name;
	private String tags;
	private String kind;
	private long count;
	private double sum;

	/**
	 * status 决定 data 的格式：C=次数，S,C=次数,总和，T=单次耗时，L=最新值，TC=次数,次数,标签，TD=次数,总和,标签。不认识的格式返回 null。
	 */
	public static MetricStat parse(Message message) {
		String[] parts = message.getData() == null ? new String[0] : message.getData().split(",", 3);
		MetricStat stat = new MetricStat();
		stat.name = message.getName();
		stat.tags = "";
		try {
			switch (message.getStatus() == null ? "" : message.getStatus()) {
			case "C" -> stat.set("count", parts[0], null);
			case "S,C" -> stat.set("duration", parts[0], parts[1]);
			case "T" -> stat.set("duration", "1", parts[0]);
			case "L" -> stat.set("latest", parts[0], null);
			case "TC" -> {
				stat.set("count", parts[0], null);
				stat.tags = parts[2];
			}
			case "TD" -> {
				stat.set("duration", parts[0], parts[1]);
				stat.tags = parts[2];
			}
			default -> {
				return null;
			}
			}
			return stat;
		} catch (NumberFormatException | ArrayIndexOutOfBoundsException e) {
			return null;
		}
	}

	public static MetricStat of(JsonNode item) {
		MetricStat stat = new MetricStat();
		stat.name = item.path("name").asText();
		stat.tags = item.path("tags").asText();
		stat.kind = item.path("kind").asText();
		stat.count = item.path("count").asLong();
		stat.sum = item.path("sum").asDouble();
		return stat;
	}

	public void add(MetricStat other) {
		if ("latest".equals(other.kind)) {
			count = other.count;
		} else {
			// 总和为 0 的耗时指标，客户端会按计数上报
			if ("duration".equals(other.kind)) {
				kind = other.kind;
			}
			count += other.count;
			sum += other.sum;
		}
	}

	public double getAvg() {
		return count == 0 ? 0 : sum / count;
	}

	private void set(String kind, String count, String sum) {
		this.kind = kind;
		this.count = Long.parseUnsignedLong(count.trim());
		this.sum = sum == null ? 0 : Long.parseLong(sum.trim());
	}
}
