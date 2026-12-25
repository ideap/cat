package com.dianping.cat.server.codec;

import com.dianping.cat.server.TestTrees;
import org.junit.jupiter.api.Test;

import java.nio.charset.StandardCharsets;
import java.time.Instant;
import java.time.ZoneId;
import java.time.format.DateTimeFormatter;

import static org.junit.jupiter.api.Assertions.assertEquals;

/** 报文格式取自 libcatclient 3.1.0 的真实抓包：毫秒被截掉末位，空指针写成 null，data 不转义。 */
class PlainTextMessageCodecTest {
	private static final String HEADER = "PT1\tpy-text\tcursor\t172.30.0.2\tcat\t5483\tcat\tpy-text-ac1e0002.5483-499490-10003\tnull\tnull\tnull\n";
	private final CodecHandler handler = new CodecHandler();
	private final long now = System.currentTimeMillis() / 1000 * 1000 + 180;

	@Test
	void decodeTruncatedMillisAndNullLiterals() {
		String time = time("GMT+8");
		MessageTree tree = decode("t" + time + "\tTrans\tT1\t\n" + "E" + time + "\tEvent\tE1\t0\tnull\t\n" + "T" + time + "\tTrans\tT1\t0\t12000us\tctx&foo=bar\t\n");
		assertEquals("", tree.getParentMessageId());
		assertEquals("", tree.getRootMessageId());
		assertEquals(now, tree.getMessage().getTimestamp());
		assertEquals(12000, tree.getMessage().getDurationMicros());
		assertEquals("ctx&foo=bar", tree.getMessage().getData());
		assertEquals("", tree.getMessage().getChildren().get(0).getData());
	}

	@Test
	void decodeUtcClient() {
		assertEquals(now, decode("A" + time("UTC") + "\tTrans\tAtomic\terror\t500000us\tnull\t\n").getMessage().getTimestamp());
	}

	@Test
	void decodeUnescapedTabAndNewline() {
		String time = time("GMT+8");
		MessageTree tree = decode("t" + time + "\tTrans\tT1\t\n" + "E" + time + "\tTabbed\ttab\t0\ta\tb\t\nc\t\n" + "T" + time + "\tTrans\tT1\t0\t0us\tnull\t\n");
		assertEquals("a\tb\t\nc", tree.getMessage().getChildren().get(0).getData());
	}

	private MessageTree decode(String records) {
		return handler.decode(TestTrees.frame((HEADER + records).getBytes(StandardCharsets.UTF_8)));
	}

	private String time(String zone) {
		return DateTimeFormatter.ofPattern("yyyy-MM-dd HH:mm:ss.SS").withZone(ZoneId.of(zone)).format(Instant.ofEpochMilli(now));
	}
}
