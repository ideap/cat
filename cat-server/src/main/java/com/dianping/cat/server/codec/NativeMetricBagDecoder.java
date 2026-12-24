package com.dianping.cat.server.codec;

public class NativeMetricBagDecoder {
	public MessageTree decode(byte[] packet) {
		ByteCursor cursor = new ByteCursor(packet);
		cursor.readInt();
		MessageTree tree = new MessageTree();
		tree.setCodec("NM1");
		tree.setPacket(packet);
		String version = cursor.readFixed(3);
		if (!"NM1".equals(version)) {
			throw new IllegalArgumentException("Unrecognized NM version: " + version);
		}
		tree.setDomain(cursor.readString());
		tree.setHostName(cursor.readString());
		tree.setIpAddress(cursor.readString());
		int size = (int) cursor.readVarint(32);
		for (int i = 0; i < size; i++) {
			MetricItem metric = new MetricItem();
			metric.setTimestamp(cursor.readVarint(64));
			metric.setName(cursor.readNullableString());
			metric.setKind(cursor.readNullableString());
			metric.setCount((int) cursor.readVarint(32));
			metric.setSum(Double.longBitsToDouble(cursor.readVarint(64)));
			metric.setDuration(cursor.readVarint(64));
			tree.getMetrics().add(metric);
		}
		return tree;
	}
}
