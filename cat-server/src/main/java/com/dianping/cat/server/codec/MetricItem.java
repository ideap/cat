package com.dianping.cat.server.codec;

import lombok.Getter;
import lombok.Setter;

@Getter
@Setter
public class MetricItem {
	private long timestamp;
	private String name;
	private String kind;
	private int count;
	private double sum;
	private long duration;
	private String data;
}
