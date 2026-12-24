package com.dianping.cat.server.report;

import lombok.Getter;
import lombok.Setter;

import java.util.ArrayList;
import java.util.List;

@Getter
@Setter
public class ProblemStat {
	private String status;
	private String type;
	private String name;
	private long count;
	private List<String> messageIds = new ArrayList<>();

	public synchronized void add(String messageId) {
		count++;
		if (messageId != null && messageIds.size() < 20 && !messageIds.contains(messageId)) {
			messageIds.add(messageId);
		}
	}
}
