package com.dianping.cat.server;

import com.dianping.cat.server.codec.CodecHandler;
import com.dianping.cat.server.codec.MessageTree;

import java.io.ByteArrayOutputStream;
import java.nio.ByteBuffer;
import java.nio.charset.StandardCharsets;

public class TestTrees {
	private static final CodecHandler HANDLER = new CodecHandler();

	public static String id(String domain, long timestamp, int index) {
		return domain + "-0a000001-" + timestamp / 3600_000L + "-" + index;
	}

	public static MessageTree tree(String domain, String messageId, byte[]... records) {
		return HANDLER.decode(packet(domain, messageId, records));
	}

	public static byte[] packet(String domain, String messageId, byte[]... records) {
		ByteArrayOutputStream out = new ByteArrayOutputStream();
		out.writeBytes("NT1".getBytes(StandardCharsets.UTF_8));
		for (String value : new String[] { domain, "host", "10.0.0.1", "main", "1", "main", messageId, "", "", "" }) {
			string(out, value);
		}
		for (byte[] record : records) {
			out.writeBytes(record);
		}
		return frame(out.toByteArray());
	}

	public static byte[] frame(byte[] payload) {
		return ByteBuffer.allocate(payload.length + 4).putInt(payload.length).put(payload).array();
	}

	public static byte[] transaction(long timestamp, String type, String name, String status, String data, long durationMicros, byte[]... children) {
		ByteArrayOutputStream out = new ByteArrayOutputStream();
		out.write('t');
		varint(out, timestamp);
		string(out, type);
		string(out, name);
		for (byte[] child : children) {
			out.writeBytes(child);
		}
		out.write('T');
		string(out, status);
		string(out, data);
		varint(out, durationMicros);
		return out.toByteArray();
	}

	public static byte[] leaf(char kind, long timestamp, String type, String name, String status, String data) {
		ByteArrayOutputStream out = new ByteArrayOutputStream();
		out.write(kind);
		varint(out, timestamp);
		for (String value : new String[] { type, name, status, data }) {
			string(out, value);
		}
		return out.toByteArray();
	}

	private static void string(ByteArrayOutputStream out, String value) {
		byte[] data = value.getBytes(StandardCharsets.UTF_8);
		varint(out, data.length);
		out.writeBytes(data);
	}

	private static void varint(ByteArrayOutputStream out, long value) {
		while ((value & ~0x7FL) != 0) {
			out.write((int) ((value & 0x7F) | 0x80));
			value >>>= 7;
		}
		out.write((int) value);
	}
}
