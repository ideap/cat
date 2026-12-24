package com.dianping.cat.server.configstore;

import com.baomidou.mybatisplus.annotation.TableName;
import com.dianping.cat.server.common.BaseEntity;
import lombok.Getter;
import lombok.Setter;

@Getter
@Setter
@TableName("cat_config")
public class CatConfig extends BaseEntity {
	private String name;
	private String content;
}
