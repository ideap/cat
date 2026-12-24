package com.dianping.cat.server.codec;

import lombok.Getter;
import lombok.Setter;

import java.util.ArrayList;
import java.util.List;

@Getter
@Setter
public class Message {
	private String kind;
	private long timestamp;
	private String type;
	private String name;
	private String status;
	private String data;
	private long durationMicros;
	private boolean completed;
	private List<Message> children = new ArrayList<>();

	public boolean success() {
		return status == null || "0".equals(status);
	}

	public long durationMillis() {
		return durationMicros / 1000L;
	}
}
