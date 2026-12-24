package com.dianping.cat.server.ingest;

import com.dianping.cat.server.config.CatProperties;
import org.junit.jupiter.api.Test;

import java.nio.charset.StandardCharsets;

import static org.junit.jupiter.api.Assertions.assertTrue;

class LenientHttpGatewayTest {
	@Test
	void rewritePythonStyleRequest() {
		LenientHttpGateway gateway = new LenientHttpGateway(new CatProperties());
		String raw = "Get http://127.0.0.1:8080/cat/s/router?op=json&domain=pycat&ip=127.0.0.1&hostname=cursor HTTP/1.0\r\nHost 127.0.0.1\r\nConnection: close\r\n\r\n";
		String rewritten = new String(gateway.rewrite(raw.getBytes(StandardCharsets.ISO_8859_1)), StandardCharsets.ISO_8859_1);
		assertTrue(rewritten.startsWith("GET /cat/s/router?op=json&domain=pycat&ip=127.0.0.1&hostname=cursor HTTP/1.0"));
		assertTrue(rewritten.contains("Host: 127.0.0.1"));
		assertTrue(rewritten.contains("Connection: close"));
		assertTrue(rewritten.endsWith("\r\n\r\n"));
		assertTrue(rewritten.indexOf("Connection: close") < rewritten.indexOf("\r\n\r\n"));
	}
}
