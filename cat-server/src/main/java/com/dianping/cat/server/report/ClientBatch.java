package com.dianping.cat.server.report;

import java.util.Map;
import java.util.TreeMap;

/**
 * 客户端预聚合数据。Event 是 {@code @次数;失败数}，Transaction 是 {@code @次数;失败数;总毫秒;桶,次数|桶,次数[;长耗时桶]}。
 */
public record ClientBatch(long count, long failCount, long sumMs, Map<Integer, Long> durations) {
	/**
	 * 格式不完全匹配时返回 null，按普通消息处理。
	 */
	public static ClientBatch parse(String data, boolean transaction) {
		if (data == null || !data.startsWith("@")) {
			return null;
		}
		String[] parts = data.substring(1).split(";", -1);
		if (transaction ? parts.length != 4 && parts.length != 5 : parts.length != 2) {
			return null;
		}
		try {
			Map<Integer, Long> durations = new TreeMap<>();
			if (transaction) {
				for (String item : parts[3].split("\\|")) {
					if (!item.isEmpty()) {
						String[] pair = item.split(",", 2);
						durations.merge(Integer.parseUnsignedInt(pair[0]), Long.parseUnsignedLong(pair[1]), Long::sum);
					}
				}
			}
			return new ClientBatch(Long.parseUnsignedLong(parts[0]), Long.parseUnsignedLong(parts[1]), transaction ? Long.parseUnsignedLong(parts[2]) : 0, durations);
		} catch (NumberFormatException | ArrayIndexOutOfBoundsException e) {
			return null;
		}
	}
}
