package com.dianping.cat.server.codec;

import java.time.LocalDateTime;
import java.time.ZoneId;
import java.time.format.DateTimeFormatter;
import java.util.ArrayDeque;
import java.util.Deque;

public class PlainTextMessageCodec {
	private static final DateTimeFormatter FORMATTER = DateTimeFormatter.ofPattern("yyyy-MM-dd HH:mm:ss.SSS");
	private static final ZoneId ZONE = ZoneId.of("GMT+8");

	public MessageTree decode(byte[] packet) {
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
		tree.setMessageId(cursor.readUtf8Until((byte) '\t'));
		tree.setParentMessageId(cursor.readUtf8Until((byte) '\t'));
		tree.setRootMessageId(cursor.readUtf8Until((byte) '\t'));
		tree.setSessionToken(cursor.readUtf8Until((byte) '\n'));
		tree.setMessage(decodeLines(cursor, tree));
		return tree;
	}

	private Message decodeLines(ByteCursor cursor, MessageTree tree) {
		Deque<Message> stack = new ArrayDeque<>();
		Message root = null;
		while (cursor.remaining() > 0) {
			char id = (char) (cursor.readByte() & 0xff);
			String timestamp = cursor.readUtf8Until((byte) '\t');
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
				String data = cursor.readUtf8Until((byte) '\t');
				cursor.readUtf8Until((byte) '\n');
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
			String data = cursor.readUtf8Until((byte) '\t');
			cursor.readUtf8Until((byte) '\n');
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

	private Message start(String kind, String timestamp, String type, String name) {
		Message message = new Message();
		message.setKind(kind);
		message.setTimestamp(parseTime(timestamp));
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

	private long parseTime(String timestamp) {
		return LocalDateTime.parse(timestamp, FORMATTER).atZone(ZONE).toInstant().toEpochMilli();
	}
}
