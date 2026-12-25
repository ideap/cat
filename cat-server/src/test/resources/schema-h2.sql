CREATE TABLE IF NOT EXISTS hourly_report (
  id bigint NOT NULL AUTO_INCREMENT PRIMARY KEY,
  del_flag bigint DEFAULT 0 NOT NULL,
  created_time timestamp DEFAULT CURRENT_TIMESTAMP NOT NULL,
  created_by varchar(100) DEFAULT 'sys' NOT NULL,
  updated_time timestamp DEFAULT CURRENT_TIMESTAMP NOT NULL,
  updated_by varchar(100) DEFAULT 'sys' NOT NULL,
  name varchar(32) NOT NULL,
  domain varchar(128) NOT NULL,
  ip varchar(64) DEFAULT '' NOT NULL,
  period timestamp NOT NULL,
  content longtext NOT NULL,
  CONSTRAINT uk_hourly_report UNIQUE (name, domain, ip, period, del_flag)
);

CREATE TABLE IF NOT EXISTS cat_config (
  id bigint NOT NULL AUTO_INCREMENT PRIMARY KEY,
  del_flag bigint DEFAULT 0 NOT NULL,
  created_time timestamp DEFAULT CURRENT_TIMESTAMP NOT NULL,
  created_by varchar(100) DEFAULT 'sys' NOT NULL,
  updated_time timestamp DEFAULT CURRENT_TIMESTAMP NOT NULL,
  updated_by varchar(100) DEFAULT 'sys' NOT NULL,
  name varchar(64) NOT NULL,
  content longtext NOT NULL,
  CONSTRAINT uk_cat_config_name UNIQUE (name, del_flag)
);
