package com.dianping.cat.server.logview;

import com.dianping.cat.server.codec.MessageTree;
import com.dianping.cat.server.config.CatProperties;
import org.junit.jupiter.api.BeforeEach;
import org.junit.jupiter.api.Test;
import org.junit.jupiter.api.io.TempDir;

import java.io.IOException;
import java.lang.reflect.Field;
import java.nio.file.Path;
import java.util.Map;

import static com.dianping.cat.server.TestTrees.id;
import static com.dianping.cat.server.TestTrees.transaction;
import static com.dianping.cat.server.TestTrees.tree;
import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertNotNull;
import static org.junit.jupiter.api.Assertions.assertNull;

class LogviewStoreTest {
	@TempDir
	private Path dir;
	private final long now = System.currentTimeMillis();
	private LogviewStore store;

	@BeforeEach
	void setUp() throws IOException {
		CatProperties properties = new CatProperties();
		properties.setLogviewDir(dir.toString());
		store = new LogviewStore(properties);
		store.init();
	}

	@Test
	void doNotKeepMessagesInMemory() throws Exception {
		store.store(tree("shop", id("shop", now, 1), transaction(now, "URL", "/x", "0", "", 1)));
		for (Field field : LogviewStore.class.getDeclaredFields()) {
			field.setAccessible(true);
			assertFalse(field.get(store) instanceof Map<?, ?> map && !map.isEmpty(), field.getName());
		}
		assertNotNull(store.find(id("shop", now, 1)));
	}

	@Test
	void findAfterRestartWhenTransactionCrossesHour() throws IOException {
		String messageId = id("shop", now, 7);
		store.store(tree("shop", messageId, transaction(now - 3 * 3600_000L, "Job", "long", "0", "", 3 * 3600_000_000L)));
		setUp();
		assertNotNull(store.find(messageId));
	}

	@Test
	void findRemoteCallAndLatestDuplicate() throws IOException {
		String remoteId = id("remote", now, 1);
		store.store(tree("shop", remoteId, transaction(now, "Service", "first", "0", "", 1)));
		store.store(tree("shop", remoteId, transaction(now, "Service", "second", "0", "", 1)));
		setUp();
		MessageTree found = store.find(remoteId);
		assertEquals("second", found.getMessage().getName());
		assertEquals("shop", found.getDomain());
		assertNull(store.find(id("remote", now, 2)));
		assertNull(store.find("bad"));
	}
}
