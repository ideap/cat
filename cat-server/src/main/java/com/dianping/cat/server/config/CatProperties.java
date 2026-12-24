package com.dianping.cat.server.config;

import lombok.Getter;
import lombok.Setter;
import org.springframework.boot.context.properties.ConfigurationProperties;
import org.springframework.stereotype.Component;

@Getter
@Setter
@Component
@ConfigurationProperties(prefix = "cat")
public class CatProperties {
	private int tcpPort = 2280;
	private String advertiseIp = "127.0.0.1";
	private int advertiseHttpPort = 8080;
	private int internalHttpPort = 8081;
	private String logviewDir = System.getProperty("user.home") + "/cat-data/logview";
	private int logviewKeepHours = 24;
	private double sample = 1.0d;
	private int longTransactionMs = 1000;
	private long flushIntervalMs = 5000L;
}
