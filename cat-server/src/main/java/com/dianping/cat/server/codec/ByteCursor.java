package com.dianping.cat.server.codec;

import java.nio.charset.StandardCharsets;

public class ByteCursor {
	private final byte[] data;
	private int index;

	public ByteCursor(byte[] data) {
		this(data, 0);
	}

	public ByteCursor(byte[] data, int index) {
		this.data = data;
		this.index = index;
	}

	public int remaining() {
		return data.length - index;
	}

	public int index() {
		return index;
	}

	public byte[] data() {
		return data;
	}

	public int readInt() {
		int value = ((data[index] & 0xff) << 24) | ((data[index + 1] & 0xff) << 16) | ((data[index + 2] & 0xff) << 8) | (data[index + 3] & 0xff);
		index += 4;
		return value;
	}

	public byte readByte() {
		return data[index++];
	}

	public String readFixed(int len) {
		String value = new String(data, index, len, StandardCharsets.UTF_8);
		index += len;
		return value;
	}

	public byte peek(int offset) {
		return data[index + offset];
	}

	public long readVarint(int bits) {
		int shift = 0;
		long result = 0;
		while (shift < bits) {
			byte b = readByte();
			result |= (long) (b & 0x7F) << shift;
			if ((b & 0x80) == 0) {
				return result;
			}
			shift += 7;
		}
		throw new IllegalArgumentException("Malformed varint");
	}

	public String readString() {
		int len = (int) readVarint(32);
		if (len == 0) {
			return "";
		}
		String value = new String(data, index, len, StandardCharsets.UTF_8);
		index += len;
		return value;
	}

	public String readNullableString() {
		if (remaining() > 0 && data[index] == -1) {
			index++;
			return null;
		}
		return readString();
	}

	public byte readUntil(byte delimiter, StringBuilder out) {
		while (index < data.length) {
			byte b = data[index++];
			if (b == delimiter) {
				return b;
			}
			out.append((char) (b & 0xff));
		}
		throw new IllegalArgumentException("Missing delimiter");
	}

	public String readUtf8Until(byte delimiter) {
		int start = index;
		while (index < data.length) {
			if (data[index++] == delimiter) {
				return new String(data, start, index - start - 1, StandardCharsets.UTF_8);
			}
		}
		throw new IllegalArgumentException("Missing delimiter");
	}
}
