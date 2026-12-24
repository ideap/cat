package com.dianping.cat.server.common;

import com.baomidou.mybatisplus.annotation.FieldFill;
import com.baomidou.mybatisplus.annotation.IdType;
import com.baomidou.mybatisplus.annotation.TableField;
import com.baomidou.mybatisplus.annotation.TableId;
import com.baomidou.mybatisplus.annotation.TableLogic;
import lombok.Getter;
import lombok.Setter;

import java.time.LocalDateTime;

@Getter
@Setter
public class BaseEntity {
	@TableId(type = IdType.AUTO)
	private Long id;
	@TableLogic(value = "0", delval = "id")
	private Long delFlag;
	@TableField(fill = FieldFill.INSERT)
	private LocalDateTime createdTime;
	@TableField(fill = FieldFill.INSERT)
	private String createdBy;
	@TableField(fill = FieldFill.INSERT_UPDATE)
	private LocalDateTime updatedTime;
	@TableField(fill = FieldFill.INSERT_UPDATE)
	private String updatedBy;
}
