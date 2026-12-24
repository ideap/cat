package com.dianping.cat.server.config;

import com.baomidou.mybatisplus.core.handlers.MetaObjectHandler;
import org.apache.ibatis.reflection.MetaObject;
import org.springframework.stereotype.Component;

import java.time.LocalDateTime;

@Component
public class MybatisMetaObjectHandler implements MetaObjectHandler {
	@Override
	public void insertFill(MetaObject metaObject) {
		strictInsertFill(metaObject, "createdTime", LocalDateTime.class, LocalDateTime.now());
		strictInsertFill(metaObject, "createdBy", String.class, "sys");
		strictInsertFill(metaObject, "updatedTime", LocalDateTime.class, LocalDateTime.now());
		strictInsertFill(metaObject, "updatedBy", String.class, "sys");
		strictInsertFill(metaObject, "delFlag", Long.class, 0L);
	}

	@Override
	public void updateFill(MetaObject metaObject) {
		strictUpdateFill(metaObject, "updatedTime", LocalDateTime.class, LocalDateTime.now());
		strictUpdateFill(metaObject, "updatedBy", String.class, "sys");
	}
}
