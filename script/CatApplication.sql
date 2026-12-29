CREATE DATABASE IF NOT EXISTS `cat` DEFAULT CHARACTER SET utf8mb4 COLLATE utf8mb4_0900_ai_ci;
USE `cat`;

CREATE TABLE IF NOT EXISTS `hourly_report` (
  `id` bigint NOT NULL AUTO_INCREMENT COMMENT '日志主键',
  `del_flag` bigint NOT NULL DEFAULT 0 COMMENT '删除标识：0正常，非0删除',
  `created_time` timestamp NOT NULL DEFAULT CURRENT_TIMESTAMP COMMENT '创建时间',
  `created_by` varchar(100) CHARACTER SET utf8mb4 COLLATE utf8mb4_0900_ai_ci NOT NULL DEFAULT 'sys' COMMENT '创建人',
  `updated_time` timestamp NOT NULL DEFAULT CURRENT_TIMESTAMP ON UPDATE CURRENT_TIMESTAMP COMMENT '更新时间',
  `updated_by` varchar(100) CHARACTER SET utf8mb4 COLLATE utf8mb4_0900_ai_ci NOT NULL DEFAULT 'sys' COMMENT '更新人',
  `name` varchar(32) NOT NULL COMMENT '报表名称: transaction/event/problem/heartbeat/business',
  `domain` varchar(128) CHARACTER SET utf8mb4 COLLATE utf8mb4_bin NOT NULL COMMENT '应用名，区分大小写',
  `ip` varchar(64) NOT NULL DEFAULT '' COMMENT '机器IP，空表示项目汇总',
  `period` datetime NOT NULL COMMENT '小时起点，服务端时区',
  `content` longtext NOT NULL COMMENT 'JSON报表内容',
  PRIMARY KEY (`id`),
  UNIQUE KEY `uk_hourly_report` (`name`,`domain`,`ip`,`period`,`del_flag`),
  KEY `idx_hourly_report_period` (`period`,`name`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_0900_ai_ci COMMENT='小时报表';

CREATE TABLE IF NOT EXISTS `cat_config` (
  `id` bigint NOT NULL AUTO_INCREMENT COMMENT '日志主键',
  `del_flag` bigint NOT NULL DEFAULT 0 COMMENT '删除标识：0正常，非0删除',
  `created_time` timestamp NOT NULL DEFAULT CURRENT_TIMESTAMP COMMENT '创建时间',
  `created_by` varchar(100) CHARACTER SET utf8mb4 COLLATE utf8mb4_0900_ai_ci NOT NULL DEFAULT 'sys' COMMENT '创建人',
  `updated_time` timestamp NOT NULL DEFAULT CURRENT_TIMESTAMP ON UPDATE CURRENT_TIMESTAMP COMMENT '更新时间',
  `updated_by` varchar(100) CHARACTER SET utf8mb4 COLLATE utf8mb4_0900_ai_ci NOT NULL DEFAULT 'sys' COMMENT '更新人',
  `name` varchar(64) NOT NULL COMMENT '配置名',
  `content` longtext NOT NULL COMMENT '配置内容',
  PRIMARY KEY (`id`),
  UNIQUE KEY `uk_cat_config_name` (`name`,`del_flag`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_0900_ai_ci COMMENT='运行配置';

CREATE TABLE IF NOT EXISTS `history_report` (
  `id` bigint NOT NULL AUTO_INCREMENT COMMENT '日志主键',
  `del_flag` bigint NOT NULL DEFAULT 0 COMMENT '删除标识：0正常，非0删除',
  `created_time` timestamp NOT NULL DEFAULT CURRENT_TIMESTAMP COMMENT '创建时间',
  `created_by` varchar(100) CHARACTER SET utf8mb4 COLLATE utf8mb4_0900_ai_ci NOT NULL DEFAULT 'sys' COMMENT '创建人',
  `updated_time` timestamp NOT NULL DEFAULT CURRENT_TIMESTAMP ON UPDATE CURRENT_TIMESTAMP COMMENT '更新时间',
  `updated_by` varchar(100) CHARACTER SET utf8mb4 COLLATE utf8mb4_0900_ai_ci NOT NULL DEFAULT 'sys' COMMENT '更新人',
  `name` varchar(32) NOT NULL COMMENT '报表名称',
  `domain` varchar(128) CHARACTER SET utf8mb4 COLLATE utf8mb4_bin NOT NULL COMMENT '应用名',
  `span` varchar(8) NOT NULL COMMENT '周期: day/week/month',
  `period` datetime NOT NULL COMMENT '周期起点，服务端时区',
  `content` longtext NOT NULL COMMENT 'JSON报表内容',
  PRIMARY KEY (`id`),
  UNIQUE KEY `uk_history_report` (`name`,`domain`,`span`,`period`,`del_flag`),
  KEY `idx_history_report_period` (`span`,`period`,`name`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_0900_ai_ci COMMENT='历史报表';

CREATE TABLE IF NOT EXISTS `alert_record` (
  `id` bigint NOT NULL AUTO_INCREMENT COMMENT '日志主键',
  `del_flag` bigint NOT NULL DEFAULT 0 COMMENT '删除标识：0正常，非0删除',
  `created_time` timestamp NOT NULL DEFAULT CURRENT_TIMESTAMP COMMENT '创建时间',
  `created_by` varchar(100) CHARACTER SET utf8mb4 COLLATE utf8mb4_0900_ai_ci NOT NULL DEFAULT 'sys' COMMENT '创建人',
  `updated_time` timestamp NOT NULL DEFAULT CURRENT_TIMESTAMP ON UPDATE CURRENT_TIMESTAMP COMMENT '更新时间',
  `updated_by` varchar(100) CHARACTER SET utf8mb4 COLLATE utf8mb4_0900_ai_ci NOT NULL DEFAULT 'sys' COMMENT '更新人',
  `rule_name` varchar(128) NOT NULL COMMENT '规则名称',
  `source` varchar(32) NOT NULL COMMENT '告警来源',
  `level` varchar(16) NOT NULL COMMENT '级别: warning/error',
  `domain` varchar(128) CHARACTER SET utf8mb4 COLLATE utf8mb4_bin NOT NULL COMMENT '应用名',
  `alert_time` datetime NOT NULL COMMENT '告警时间，服务端时区',
  `alert_value` double NOT NULL DEFAULT 0 COMMENT '触发时的取值',
  `content` varchar(1024) NOT NULL COMMENT '告警内容',
  `delivery` varchar(512) NOT NULL DEFAULT '' COMMENT '通知结果',
  PRIMARY KEY (`id`),
  KEY `idx_alert_record_time` (`alert_time`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_0900_ai_ci COMMENT='告警记录';

CREATE TABLE IF NOT EXISTS `cluster_node` (
  `id` bigint NOT NULL AUTO_INCREMENT COMMENT '日志主键',
  `del_flag` bigint NOT NULL DEFAULT 0 COMMENT '删除标识：0正常，非0删除',
  `created_time` timestamp NOT NULL DEFAULT CURRENT_TIMESTAMP COMMENT '创建时间',
  `created_by` varchar(100) CHARACTER SET utf8mb4 COLLATE utf8mb4_0900_ai_ci NOT NULL DEFAULT 'sys' COMMENT '创建人',
  `updated_time` timestamp NOT NULL DEFAULT CURRENT_TIMESTAMP ON UPDATE CURRENT_TIMESTAMP COMMENT '更新时间',
  `updated_by` varchar(100) CHARACTER SET utf8mb4 COLLATE utf8mb4_0900_ai_ci NOT NULL DEFAULT 'sys' COMMENT '更新人',
  `node_id` varchar(64) NOT NULL COMMENT '节点标识',
  `ip` varchar(64) NOT NULL COMMENT '下发给客户端的地址',
  `tcp_port` int NOT NULL COMMENT '采集端口',
  `http_url` varchar(255) NOT NULL COMMENT '节点间访问地址',
  `seen_ms` bigint NOT NULL COMMENT '最近心跳毫秒时间戳',
  `stats` text NOT NULL COMMENT '节点自监控JSON',
  PRIMARY KEY (`id`),
  UNIQUE KEY `uk_cluster_node` (`node_id`,`del_flag`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_0900_ai_ci COMMENT='集群节点';
