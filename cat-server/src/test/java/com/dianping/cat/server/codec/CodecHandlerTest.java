package com.dianping.cat.server.codec;

import org.junit.jupiter.api.Test;

import java.io.ByteArrayOutputStream;
import java.nio.charset.StandardCharsets;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertNotNull;
import static org.junit.jupiter.api.Assertions.assertTrue;

class CodecHandlerTest {
	private final CodecHandler handler = new CodecHandler();

	@Test
	void decodeNt1TransactionTree() {
		byte[] packet = nt1Packet();
		MessageTree tree = handler.decode(packet);
		assertEquals("NT1", tree.getCodec());
		assertEquals("shop", tree.getDomain());
		assertEquals("shop-c0a80101-487000-1", tree.getMessageId());
		assertNotNull(tree.getMessage());
		assertEquals("URL", tree.getMessage().getType());
		assertEquals("/buy", tree.getMessage().getName());
		assertEquals("0", tree.getMessage().getStatus());
		assertEquals(2, tree.getMessage().getChildren().size());
		assertEquals("event", tree.getMessage().getChildren().get(0).getKind());
		assertEquals("metric", tree.getMessage().getChildren().get(1).getKind());
		assertEquals(1, tree.getMetrics().size());
	}

	@Test
	void decodePt1Event() {
		String body = "PT1\tpay\thost\t10.0.0.1\tg\t1\tmain\tpay-0a000001-487000-2\t\t\t\n" + "E2026-12-24 12:00:00.000\tRemoteCall\torder\t0\t\t\n";
		byte[] payload = body.getBytes(StandardCharsets.UTF_8);
		byte[] packet = frame(payload);
		MessageTree tree = handler.decode(packet);
		assertEquals("PT1", tree.getCodec());
		assertEquals("pay", tree.getDomain());
		assertEquals("event", tree.getMessage().getKind());
		assertEquals("RemoteCall", tree.getMessage().getType());
	}

	@Test
	void decodeNm1MetricBag() {
		ByteArrayOutputStream out = new ByteArrayOutputStream();
		writeBytes(out, "NM1".getBytes(StandardCharsets.UTF_8));
		writeString(out, "metric-app");
		writeString(out, "host");
		writeString(out, "10.0.0.2");
		writeVarint(out, 1);
		writeVarint(out, 1_700_000_000_000L);
		writeString(out, "qps");
		writeString(out, "C");
		writeVarint(out, 3);
		writeVarint(out, Double.doubleToLongBits(3.0d));
		writeVarint(out, 0);
		MessageTree tree = handler.decode(frame(out.toByteArray()));
		assertEquals("NM1", tree.getCodec());
		assertEquals("metric-app", tree.getDomain());
		assertEquals(1, tree.getMetrics().size());
		assertEquals("qps", tree.getMetrics().get(0).getName());
		assertEquals(3, tree.getMetrics().get(0).getCount());
		assertTrue(tree.getMetrics().get(0).getSum() > 2.9);
	}

	private byte[] nt1Packet() {
		ByteArrayOutputStream out = new ByteArrayOutputStream();
		writeBytes(out, "NT1".getBytes(StandardCharsets.UTF_8));
		writeString(out, "shop");
		writeString(out, "host");
		writeString(out, "192.168.1.1");
		writeString(out, "g");
		writeString(out, "1");
		writeString(out, "main");
		writeString(out, "shop-c0a80101-487000-1");
		writeString(out, "");
		writeString(out, "");
		writeString(out, "");
		out.write('t');
		writeVarint(out, 1_700_000_000_000L);
		writeString(out, "URL");
		writeString(out, "/buy");
		out.write('E');
		writeVarint(out, 1_700_000_000_001L);
		writeString(out, "SQL");
		writeString(out, "select");
		writeString(out, "0");
		writeString(out, "");
		out.write('M');
		writeVarint(out, 1_700_000_000_002L);
		writeString(out, "C");
		writeString(out, "order");
		writeString(out, "1");
		writeString(out, "1");
		out.write('T');
		writeString(out, "0");
		writeString(out, "");
		writeVarint(out, 12_000);
		return frame(out.toByteArray());
	}

	private byte[] frame(byte[] payload) {
		byte[] packet = new byte[payload.length + 4];
		int length = payload.length;
		packet[0] = (byte) ((length >>> 24) & 0xff);
		packet[1] = (byte) ((length >>> 16) & 0xff);
		packet[2] = (byte) ((length >>> 8) & 0xff);
		packet[3] = (byte) (length & 0xff);
		System.arraycopy(payload, 0, packet, 4, payload.length);
		return packet;
	}

	private void writeString(ByteArrayOutputStream out, String value) {
		byte[] data = value.getBytes(StandardCharsets.UTF_8);
		writeVarint(out, data.length);
		writeBytes(out, data);
	}

	private void writeVarint(ByteArrayOutputStream out, long value) {
		while (true) {
			if ((value & ~0x7FL) == 0) {
				out.write((int) value);
				return;
			}
			out.write((int) ((value & 0x7F) | 0x80));
			value >>>= 7;
		}
	}

	private void writeBytes(ByteArrayOutputStream out, byte[] data) {
		out.write(data, 0, data.length);
	}
}
