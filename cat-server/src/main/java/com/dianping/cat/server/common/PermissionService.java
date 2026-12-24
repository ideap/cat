package com.dianping.cat.server.common;

import org.springframework.stereotype.Component;

@Component("ss")
public class PermissionService {
	public boolean hasPermission(String permission) {
		return true;
	}
}
