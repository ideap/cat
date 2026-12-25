package com.dianping.cat.server.ingest;

import com.dianping.cat.server.CatServerApplication;
import com.dianping.cat.server.TestTrees;
import com.fasterxml.jackson.databind.ObjectMapper;
import org.junit.jupiter.api.Test;
import org.springframework.boot.builder.SpringApplicationBuilder;
import org.springframework.context.ConfigurableApplicationContext;
import org.springframework.jdbc.core.JdbcTemplate;
import org.springframework.jdbc.datasource.DriverManagerDataSource;

import java.io.OutputStream;
import java.net.ServerSocket;
import java.net.Socket;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertTrue;

class ShutdownFlushTest {
	private static final String URL = "jdbc:h2:mem:shutdown;MODE=MySQL;DATABASE_TO_LOWER=TRUE;DB_CLOSE_DELAY=-1";

	@Test
	void flushReceivedMessagesOnShutdown() throws Exception {
		int port;
		try (ServerSocket probe = new ServerSocket(0)) {
			port = probe.getLocalPort();
		}
		ConfigurableApplicationContext context = new SpringApplicationBuilder(CatServerApplication.class).profiles("test").run("--spring.datasource.url=" + URL, "--cat.tcp-port=" + port, "--server.port=0");
		long now = System.currentTimeMillis();
		try (Socket client = new Socket("127.0.0.1", port); Socket idle = new Socket("127.0.0.1", port)) {
			OutputStream out = client.getOutputStream();
			for (int i = 0; i < 500; i++) {
				out.write(TestTrees.packet("stop", TestTrees.id("stop", now, i), TestTrees.transaction(now, "S", "s", "0", "", 1000)));
			}
			out.flush();
			long start = System.currentTimeMillis();
			context.close();
			assertTrue(System.currentTimeMillis() - start < 8000);
			assertTrue(idle.isConnected());
		}
		String content = new JdbcTemplate(new DriverManagerDataSource(URL, "sa", "")).queryForObject("select content from hourly_report where name='transaction' and domain='stop'", String.class);
		assertEquals(500, new ObjectMapper().readTree(content).path("items").path(0).path("count").asLong());
	}
}
