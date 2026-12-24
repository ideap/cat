package com.dianping.cat.server.report;

import lombok.Getter;
import lombok.Setter;

@Getter
@Setter
public class HeartbeatStat {
	private String ip;
	private String type;
	private String name;
	private long timestamp;
	private String data;
}
