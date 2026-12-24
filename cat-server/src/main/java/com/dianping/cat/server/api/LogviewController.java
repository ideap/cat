package com.dianping.cat.server.api;

import com.dianping.cat.server.codec.Message;
import com.dianping.cat.server.codec.MessageTree;
import com.dianping.cat.server.common.Response;
import com.dianping.cat.server.common.ResponseUtils;
import com.dianping.cat.server.logview.LogviewStore;
import org.springframework.security.access.prepost.PreAuthorize;
import org.springframework.web.bind.annotation.GetMapping;
import org.springframework.web.bind.annotation.RequestMapping;
import org.springframework.web.bind.annotation.RequestParam;
import org.springframework.web.bind.annotation.RestController;

import java.util.ArrayList;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;

@RestController
@RequestMapping("/api/logview")
public class LogviewController {
	private final LogviewStore logviewStore;

	public LogviewController(LogviewStore logviewStore) {
		this.logviewStore = logviewStore;
	}

	@GetMapping
	@PreAuthorize("@ss.hasPermission('logview:message:query')")
	public Response<Map<String, Object>> query(@RequestParam("messageId") String messageId) {
		MessageTree tree = logviewStore.find(messageId);
		if (tree == null) {
			return ResponseUtils.fail("Logview not found: " + messageId);
		}
		Map<String, Object> view = new LinkedHashMap<>();
		view.put("messageId", tree.getMessageId());
		view.put("domain", tree.getDomain());
		view.put("ip", tree.getIpAddress());
		view.put("hostName", tree.getHostName());
		view.put("rootMessageId", tree.getRootMessageId());
		view.put("parentMessageId", tree.getParentMessageId());
		view.put("threadName", tree.getThreadName());
		view.put("message", toView(tree.getMessage()));
		return ResponseUtils.success(view);
	}

	private Map<String, Object> toView(Message message) {
		if (message == null) {
			return null;
		}
		Map<String, Object> view = new LinkedHashMap<>();
		view.put("kind", message.getKind());
		view.put("timestamp", message.getTimestamp());
		view.put("type", message.getType());
		view.put("name", message.getName());
		view.put("status", message.getStatus());
		view.put("data", message.getData());
		view.put("durationMicros", message.getDurationMicros());
		List<Map<String, Object>> children = new ArrayList<>();
		for (Message child : message.getChildren()) {
			children.add(toView(child));
		}
		view.put("children", children);
		return view;
	}
}
