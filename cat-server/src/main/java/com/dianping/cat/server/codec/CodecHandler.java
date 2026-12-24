package com.dianping.cat.server.codec;

public class CodecHandler {
	private final NativeMessageCodec nativeCodec = new NativeMessageCodec();
	private final PlainTextMessageCodec plainCodec = new PlainTextMessageCodec();
	private final NativeMetricBagDecoder metricDecoder = new NativeMetricBagDecoder();

	public MessageTree decode(byte[] packet) {
		if (packet.length < 7) {
			throw new IllegalArgumentException("Packet too short");
		}
		String hint = new String(packet, 4, 3);
		return switch (hint) {
			case "PT1" -> plainCodec.decode(packet);
			case "NT1" -> nativeCodec.decode(packet);
			case "NM1" -> metricDecoder.decode(packet);
			default -> throw new IllegalArgumentException("Unknown codec: " + hint);
		};
	}
}
