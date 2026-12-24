package com.dianping.cat.server.codec;

import lombok.Getter;
import lombok.Setter;

import java.util.ArrayList;
import java.util.List;

@Getter
@Setter
public class MessageTree {
	private String codec;
	private String domain;
	private String hostName;
	private String ipAddress;
	private String threadGroupName;
	private String threadId;
	private String threadName;
	private String messageId;
	private String parentMessageId;
	private String rootMessageId;
	private String sessionToken;
	private Message message;
	private List<MetricItem> metrics = new ArrayList<>();
	private byte[] packet;
}
