package com.dianping.cat.server.api;

import com.dianping.cat.server.common.Response;
import com.dianping.cat.server.common.ResponseUtils;
import com.dianping.cat.server.configstore.RuntimeConfigService;
import org.springframework.security.access.prepost.PreAuthorize;
import org.springframework.web.bind.annotation.GetMapping;
import org.springframework.web.bind.annotation.PutMapping;
import org.springframework.web.bind.annotation.RequestBody;
import org.springframework.web.bind.annotation.RequestMapping;
import org.springframework.web.bind.annotation.RestController;

import java.util.Map;

@RestController
@RequestMapping("/api/config")
public class ConfigController {
	private final RuntimeConfigService runtimeConfigService;

	public ConfigController(RuntimeConfigService runtimeConfigService) {
		this.runtimeConfigService = runtimeConfigService;
	}

	@GetMapping
	@PreAuthorize("@ss.hasPermission('config:runtime:query')")
	public Response<Map<String, Object>> query() {
		return ResponseUtils.success(runtimeConfigService.view());
	}

	@PutMapping
	@PreAuthorize("@ss.hasPermission('config:runtime:update')")
	public Response<Map<String, Object>> update(@RequestBody Map<String, Object> body) {
		try {
			return ResponseUtils.success(runtimeConfigService.update(body));
		} catch (IllegalArgumentException e) {
			return ResponseUtils.fail(e.getMessage());
		}
	}
}
