package com.dianping.cat.server.api;

import com.dianping.cat.server.config.CatProperties;
import org.springframework.http.MediaType;
import org.springframework.security.access.prepost.PreAuthorize;
import org.springframework.web.bind.annotation.GetMapping;
import org.springframework.web.bind.annotation.RequestParam;
import org.springframework.web.bind.annotation.RestController;

@RestController
public class RouterController {
	private final CatProperties properties;

	public RouterController(CatProperties properties) {
		this.properties = properties;
	}

	@GetMapping(value = "/cat/s/router", produces = MediaType.TEXT_PLAIN_VALUE)
	@PreAuthorize("@ss.hasPermission('router:config:query')")
	public String router(@RequestParam(value = "op", required = false, defaultValue = "xml") String op) {
		String routers = properties.getAdvertiseIp() + ":" + properties.getTcpPort() + ";";
		if ("json".equals(op)) {
			return "{\"kvs\":{\"routers\":\"" + routers + "\",\"sample\":\"" + properties.getSample() + "\",\"block\":\"false\",\"startTransactionTypes\":\"SQL\",\"matchTransactionTypes\":\"SQL\"}}";
		}
		return """
				<?xml version="1.0" encoding="utf-8"?>
				<property-config>
				   <property id="routers" value="%s"/>
				   <property id="sample" value="%s"/>
				   <property id="block" value="false"/>
				   <property id="startTransactionTypes" value="SQL"/>
				   <property id="matchTransactionTypes" value="SQL"/>
				</property-config>
				""".formatted(routers, properties.getSample());
	}

	@GetMapping(value = "/cat/s/launch", produces = MediaType.APPLICATION_XML_VALUE)
	@PreAuthorize("@ss.hasPermission('router:config:query')")
	public String launch() {
		return """
				<?xml version="1.0" encoding="utf-8"?>
				<config mode="client">
				   <servers>
				      <server ip="%s" port="%d" http-port="%d"/>
				   </servers>
				</config>
				""".formatted(properties.getAdvertiseIp(), properties.getTcpPort(), properties.getAdvertiseHttpPort());
	}
}
