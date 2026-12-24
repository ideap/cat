package com.dianping.cat.server.common;

import lombok.Getter;
import lombok.Setter;

@Getter
@Setter
public class Response<T> {
	private int code;
	private String message;
	private T data;
}
