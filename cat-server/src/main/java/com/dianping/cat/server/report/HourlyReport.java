package com.dianping.cat.server.report;

import com.baomidou.mybatisplus.annotation.TableName;
import com.dianping.cat.server.common.BaseEntity;
import lombok.Getter;
import lombok.Setter;

import java.time.LocalDateTime;

@Getter
@Setter
@TableName("hourly_report")
public class HourlyReport extends BaseEntity {
	private String name;
	private String domain;
	private String ip;
	private LocalDateTime period;
	private String content;
}
