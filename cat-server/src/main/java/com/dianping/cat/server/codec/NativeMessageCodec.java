package com.dianping.cat.server.codec;

import java.util.ArrayDeque;
import java.util.Deque;

public class NativeMessageCodec {
	public MessageTree decode(byte[] packet) {
		ByteCursor cursor = new ByteCursor(packet);
		cursor.readInt();
		MessageTree tree = new MessageTree();
		tree.setCodec("NT1");
		tree.setPacket(packet);
		String version = cursor.readFixed(3);
		if (!"NT1".equals(version)) {
			throw new IllegalArgumentException("Unrecognized NT version: " + version);
		}
		tree.setDomain(cursor.readString());
		tree.setHostName(cursor.readString());
		tree.setIpAddress(cursor.readString());
		tree.setThreadGroupName(cursor.readString());
		tree.setThreadId(cursor.readString());
		tree.setThreadName(cursor.readString());
		tree.setMessageId(cursor.readString());
		tree.setParentMessageId(cursor.readString());
		tree.setRootMessageId(cursor.readString());
		tree.setSessionToken(cursor.readString());
		tree.setMessage(decodeMessages(cursor, tree));
		return tree;
	}

	private Message decodeMessages(ByteCursor cursor, MessageTree tree) {
		Deque<Message> stack = new ArrayDeque<>();
		Message root = null;
		while (cursor.remaining() > 0) {
			char id = (char) (cursor.readByte() & 0xff);
			switch (id) {
			case 't' -> {
				Message tx = readStart(cursor, "transaction");
				if (!stack.isEmpty()) {
					stack.peek().getChildren().add(tx);
				} else if (root == null) {
					root = tx;
				}
				stack.push(tx);
			}
			case 'T' -> {
				Message tx = stack.pop();
				tx.setStatus(cursor.readString());
				tx.setData(cursor.readString());
				tx.setDurationMicros(cursor.readVarint(64));
				tx.setCompleted(true);
				if (stack.isEmpty()) {
					root = tx;
				}
			}
			case 'E', 'M', 'H', 'L' -> {
				Message msg = readLeaf(cursor, switch (id) {
					case 'E' -> "event";
					case 'M' -> "metric";
					case 'H' -> "heartbeat";
					default -> "trace";
				});
				if (id == 'M') {
					MetricItem metric = new MetricItem();
					metric.setTimestamp(msg.getTimestamp());
					metric.setName(msg.getName());
					metric.setKind(msg.getStatus());
					metric.setData(msg.getData());
					tree.getMetrics().add(metric);
				}
				if (!stack.isEmpty()) {
					stack.peek().getChildren().add(msg);
				} else if (root == null) {
					root = msg;
				}
			}
			default -> throw new IllegalArgumentException("Unsupported NT1 type: " + id);
			}
		}
		return root;
	}

	private Message readStart(ByteCursor cursor, String kind) {
		Message message = new Message();
		message.setKind(kind);
		message.setTimestamp(cursor.readVarint(64));
		message.setType(cursor.readString());
		message.setName(cursor.readString());
		return message;
	}

	private Message readLeaf(ByteCursor cursor, String kind) {
		Message message = readStart(cursor, kind);
		message.setStatus(cursor.readString());
		message.setData(cursor.readString());
		message.setCompleted(true);
		return message;
	}
}
