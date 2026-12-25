package com.dianping.cat.server.codec;

import java.nio.charset.StandardCharsets;
import java.time.LocalDateTime;
import java.time.ZoneOffset;
import java.time.format.DateTimeFormatter;
import java.util.ArrayDeque;
import java.util.Deque;
import java.util.regex.Pattern;

public class PlainTextMessageCodec {
	private static final DateTimeFormatter FORMATTER = DateTimeFormatter.ofPattern("yyyy-MM-dd HH:mm:ss.SSS");
	private static final ZoneOffset ZONE = ZoneOffset.ofHours(8);
	private static final Pattern RECORD_START = Pattern.compile("[tTAEMHL]\\d{4}-\\d{2}-\\d{2} \\d{2}:\\d{2}:\\d{2}\\.");
	private static final int RECORD_START_LENGTH = 21;

	/**
	 * 报文里是客户端本地时间，没有时区。最后一条记录几乎就是发送时刻，按 GMT+8 和 UTC 哪个更接近接收时刻来判断。
	 */
	public MessageTree decode(byte[] packet, long receivedAt) {
		long[] last = new long[1];
		MessageTree tree = decode(packet, ZONE, last);
		long utc = last[0] + ZONE.getTotalSeconds() * 1000L;
		return Math.abs(last[0] - receivedAt) <= Math.abs(utc - receivedAt) ? tree : decode(packet, ZoneOffset.UTC, last);
	}

	private MessageTree decode(byte[] packet, ZoneOffset zone, long[] last) {
		ByteCursor cursor = new ByteCursor(packet);
		cursor.readInt();
		MessageTree tree = new MessageTree();
		tree.setCodec("PT1");
		tree.setPacket(packet);
		String version = cursor.readUtf8Until((byte) '\t');
		if (!"PT1".equals(version)) {
			throw new IllegalArgumentException("Unrecognized PT version: " + version);
		}
		tree.setDomain(cursor.readUtf8Until((byte) '\t'));
		tree.setHostName(cursor.readUtf8Until((byte) '\t'));
		tree.setIpAddress(cursor.readUtf8Until((byte) '\t'));
		tree.setThreadGroupName(cursor.readUtf8Until((byte) '\t'));
		tree.setThreadId(cursor.readUtf8Until((byte) '\t'));
		tree.setThreadName(cursor.readUtf8Until((byte) '\t'));
		tree.setMessageId(text(cursor.readUtf8Until((byte) '\t')));
		tree.setParentMessageId(text(cursor.readUtf8Until((byte) '\t')));
		tree.setRootMessageId(text(cursor.readUtf8Until((byte) '\t')));
		tree.setSessionToken(text(cursor.readUtf8Until((byte) '\n')));
		tree.setMessage(decodeLines(cursor, tree, zone, last));
		return tree;
	}

	private Message decodeLines(ByteCursor cursor, MessageTree tree, ZoneOffset zone, long[] last) {
		Deque<Message> stack = new ArrayDeque<>();
		Message root = null;
		while (cursor.remaining() > 0) {
			char id = (char) (cursor.readByte() & 0xff);
			long timestamp = parseTime(cursor.readUtf8Until((byte) '\t'), zone);
			last[0] = timestamp;
			String type = cursor.readUtf8Until((byte) '\t');
			String name = cursor.readUtf8Until((byte) '\t');
			if (id == 't') {
				cursor.readUtf8Until((byte) '\n');
				Message tx = start(kind("transaction"), timestamp, type, name);
				attach(stack, tx);
				if (root == null) {
					root = tx;
				}
				stack.push(tx);
				continue;
			}
			String status = cursor.readUtf8Until((byte) '\t');
			if (id == 'A' || id == 'T') {
				String duration = cursor.readUtf8Until((byte) '\t');
				String data = readData(cursor);
				Message tx = id == 'A' ? start("transaction", timestamp, type, name) : stack.pop();
				tx.setStatus(status);
				tx.setData(data);
				tx.setDurationMicros(parseDuration(duration));
				tx.setCompleted(true);
				if (id == 'A') {
					attach(stack, tx);
				}
				if (stack.isEmpty()) {
					root = tx;
				}
				continue;
			}
			String data = readData(cursor);
			Message leaf = start(kind(id), timestamp, type, name);
			leaf.setStatus(status);
			leaf.setData(data);
			leaf.setCompleted(true);
			if (id == 'M') {
				MetricItem metric = new MetricItem();
				metric.setTimestamp(leaf.getTimestamp());
				metric.setName(leaf.getName());
				metric.setKind(leaf.getStatus());
				metric.setData(leaf.getData());
				tree.getMetrics().add(metric);
			}
			attach(stack, leaf);
			if (stack.isEmpty() && root == null) {
				root = leaf;
			}
		}
		return root;
	}

	private void attach(Deque<Message> stack, Message message) {
		if (!stack.isEmpty()) {
			stack.peek().getChildren().add(message);
		}
	}

	private Message start(String kind, long timestamp, String type, String name) {
		Message message = new Message();
		message.setKind(kind);
		message.setTimestamp(timestamp);
		message.setType(type);
		message.setName(name);
		return message;
	}

	private String kind(char id) {
		return switch (id) {
			case 'E' -> "event";
			case 'M' -> "metric";
			case 'H' -> "heartbeat";
			default -> "trace";
		};
	}

	private String kind(String kind) {
		return kind;
	}

	private long parseDuration(String duration) {
		String value = duration.endsWith("us") ? duration.substring(0, duration.length() - 2) : duration;
		return Long.parseLong(value);
	}

	/**
	 * C 客户端把空指针写成 null。
	 */
	private String text(String value) {
		return "null".equals(value) ? "" : value;
	}

	/**
	 * C 客户端不转义 TAB 和换行，所以 data 的结尾是一个 TAB 加换行，并且后面没有内容或者是下一条记录。
	 */
	private String readData(ByteCursor cursor) {
		byte[] data = cursor.data();
		for (int i = cursor.index(); i + 1 < data.length; i++) {
			if (data[i] == '\t' && data[i + 1] == '\n' && isRecordEnd(data, i + 2)) {
				String value = cursor.readFixed(i - cursor.index());
				cursor.readFixed(2);
				return text(value);
			}
		}
		throw new IllegalArgumentException("Missing delimiter");
	}

	private boolean isRecordEnd(byte[] data, int index) {
		return index == data.length || index + RECORD_START_LENGTH <= data.length && RECORD_START.matcher(new String(data, index, RECORD_START_LENGTH, StandardCharsets.ISO_8859_1)).matches();
	}

	/**
	 * libcatclient 3.1.0 会截掉毫秒的末位，按左对齐补零。
	 */
	private long parseTime(String timestamp, ZoneOffset zone) {
		String value = timestamp.length() < 23 ? timestamp + "0".repeat(23 - timestamp.length()) : timestamp;
		return LocalDateTime.parse(value, FORMATTER).toInstant(zone).toEpochMilli();
	}
}
