package com.dianping.cat.server.common;

public final class ResponseUtils {
	private ResponseUtils() {
	}

	public static <T> Response<T> success(T data) {
		Response<T> response = new Response<>();
		response.setCode(0);
		response.setMessage("ok");
		response.setData(data);
		return response;
	}

	public static <T> Response<T> fail(String message) {
		Response<T> response = new Response<>();
		response.setCode(1);
		response.setMessage(message);
		return response;
	}
}
