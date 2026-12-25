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
  `period` datetime NOT NULL COMMENT '小时起点',
  `content` longtext NOT NULL COMMENT 'JSON报表内容',
  PRIMARY KEY (`id`),
  UNIQUE KEY `uk_hourly_report` (`name`,`domain`,`ip`,`period`,`del_flag`),
  KEY `idx_hourly_report_period` (`period`,`name`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_0900_ai_ci COMMENT='小时报表';

-- 旧库的应用名不区分大小写，会让两个应用共用一行。定义已相同时这条语句不改动表
ALTER TABLE `hourly_report` MODIFY `domain` varchar(128) CHARACTER SET utf8mb4 COLLATE utf8mb4_bin NOT NULL COMMENT '应用名，区分大小写';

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
