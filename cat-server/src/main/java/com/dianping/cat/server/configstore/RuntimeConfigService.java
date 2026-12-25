package com.dianping.cat.server.configstore;

import com.baomidou.mybatisplus.core.conditions.query.LambdaQueryWrapper;
import com.dianping.cat.server.config.CatProperties;
import com.fasterxml.jackson.core.type.TypeReference;
import com.fasterxml.jackson.databind.ObjectMapper;
import jakarta.annotation.PostConstruct;
import org.slf4j.Logger;
import org.slf4j.LoggerFactory;
import org.springframework.stereotype.Service;

import java.util.LinkedHashMap;
import java.util.Map;

@Service
public class RuntimeConfigService {
	private static final Logger log = LoggerFactory.getLogger(RuntimeConfigService.class);
	private static final double MIN_SAMPLE = 0.000001d;
	private final CatConfigMapper mapper;
	private final CatProperties properties;
	private final ObjectMapper objectMapper;

	public RuntimeConfigService(CatConfigMapper mapper, CatProperties properties, ObjectMapper objectMapper) {
		this.mapper = mapper;
		this.properties = properties;
		this.objectMapper = objectMapper;
	}

	@PostConstruct
	public void load() {
		Map<String, Object> stored = read();
		if (stored.get("advertiseIp") instanceof String ip && !ip.isBlank()) {
			properties.setAdvertiseIp(ip);
		}
		if (stored.get("sample") != null) {
			try {
				properties.setSample(parseSample(stored.get("sample")));
			} catch (IllegalArgumentException e) {
				log.warn("Ignore stored sample: {}", e.getMessage());
			}
		}
		parseSample(properties.getSample());
		if (stored.get("logviewKeepHours") instanceof Number hours) {
			properties.setLogviewKeepHours(hours.intValue());
		}
		if (stored.get("longTransactionMs") instanceof Number threshold) {
			properties.setLongTransactionMs(threshold.intValue());
		}
	}

	public Map<String, Object> view() {
		Map<String, Object> view = new LinkedHashMap<>();
		view.put("tcpPort", properties.getTcpPort());
		view.put("httpPort", properties.getAdvertiseHttpPort());
		view.put("advertiseIp", properties.getAdvertiseIp());
		view.put("logviewDir", properties.getLogviewDir());
		view.put("logviewKeepHours", properties.getLogviewKeepHours());
		view.put("sample", properties.getSample());
		view.put("longTransactionMs", properties.getLongTransactionMs());
		return view;
	}

	public Map<String, Object> update(Map<String, Object> incoming) {
		Double sample = incoming.get("sample") == null ? null : parseSample(incoming.get("sample"));
		if (incoming.get("advertiseIp") instanceof String ip && !ip.isBlank()) {
			properties.setAdvertiseIp(ip);
		}
		if (sample != null) {
			properties.setSample(sample);
		}
		if (incoming.get("logviewKeepHours") != null) {
			properties.setLogviewKeepHours(Integer.parseInt(incoming.get("logviewKeepHours").toString()));
		}
		if (incoming.get("longTransactionMs") != null) {
			properties.setLongTransactionMs(Integer.parseInt(incoming.get("longTransactionMs").toString()));
		}
		write(view());
		return view();
	}

	/**
	 * C 客户端用 1/采样率 的整数部分取模，采样率为 0 或极小时会除零，直接让 Python 业务进程崩溃。
	 */
	private double parseSample(Object value) {
		double sample;
		try {
			sample = Double.parseDouble(value.toString());
		} catch (NumberFormatException e) {
			sample = Double.NaN;
		}
		if (!(sample >= MIN_SAMPLE && sample <= 1)) {
			throw new IllegalArgumentException("采样率必须在 0.000001 到 1 之间，当前是 \"" + value + "\"。采样率为 0 会让 Python 客户端崩溃");
		}
		return sample;
	}

	private Map<String, Object> read() {
		CatConfig config = mapper.selectOne(new LambdaQueryWrapper<CatConfig>().eq(CatConfig::getName, "runtime").last("limit 1"));
		if (config == null) {
			return Map.of();
		}
		try {
			return objectMapper.readValue(config.getContent(), new TypeReference<>() {
			});
		} catch (Exception e) {
			return Map.of();
		}
	}

	private void write(Map<String, Object> view) {
		try {
			String content = objectMapper.writeValueAsString(view);
			CatConfig existing = mapper.selectOne(new LambdaQueryWrapper<CatConfig>().eq(CatConfig::getName, "runtime").last("limit 1"));
			if (existing == null) {
				CatConfig config = new CatConfig();
				config.setName("runtime");
				config.setContent(content);
				mapper.insert(config);
			} else {
				existing.setContent(content);
				mapper.updateById(existing);
			}
		} catch (Exception e) {
			throw new IllegalStateException("Save config failed", e);
		}
	}
}
