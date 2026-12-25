package com.dianping.cat.server.logview;

import com.dianping.cat.server.codec.CodecHandler;
import com.dianping.cat.server.codec.MessageTree;
import com.dianping.cat.server.config.CatProperties;
import jakarta.annotation.PostConstruct;
import org.slf4j.Logger;
import org.slf4j.LoggerFactory;
import org.springframework.scheduling.annotation.Scheduled;
import org.springframework.stereotype.Component;

import java.io.BufferedReader;
import java.io.IOException;
import java.io.RandomAccessFile;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.time.Instant;
import java.time.LocalDateTime;
import java.time.ZoneId;
import java.time.format.DateTimeFormatter;

@Component
public class LogviewStore {
	private static final Logger log = LoggerFactory.getLogger(LogviewStore.class);
	private static final DateTimeFormatter HOUR = DateTimeFormatter.ofPattern("yyyyMMddHH");
	private final CatProperties properties;
	private final CodecHandler codecHandler = new CodecHandler();

	public LogviewStore(CatProperties properties) {
		this.properties = properties;
	}

	@PostConstruct
	public void init() throws IOException {
		Files.createDirectories(Path.of(properties.getLogviewDir()));
	}

	public synchronized void store(MessageTree tree) {
		MessageId id = MessageId.parse(tree.getMessageId());
		if (id == null) {
			return;
		}
		try {
			String domain = safe(id.domain());
			Path dir = Path.of(properties.getLogviewDir(), hourKey(id));
			Files.createDirectories(dir);
			Path data = dir.resolve(domain + ".dat");
			Path index = dir.resolve(domain + ".idx");
			byte[] packet = tree.getPacket();
			try (RandomAccessFile raf = new RandomAccessFile(data.toFile(), "rw")) {
				long offset = raf.length();
				raf.seek(offset);
				raf.writeInt(packet.length);
				raf.write(packet);
				String line = tree.getMessageId() + "\t" + offset + "\n";
				Files.writeString(index, line, StandardCharsets.UTF_8, java.nio.file.StandardOpenOption.CREATE, java.nio.file.StandardOpenOption.APPEND);
			}
		} catch (Exception e) {
			log.warn("Store logview failed: {}", e.getMessage());
		}
	}

	/**
	 * 写入和查找都按 messageId 里的应用名和小时定位。没有内存索引，直接扫描该小时的索引文件。
	 */
	public MessageTree find(String messageId) {
		MessageId id = MessageId.parse(messageId);
		if (id == null) {
			return null;
		}
		try {
			Path dir = Path.of(properties.getLogviewDir(), hourKey(id));
			Path index = dir.resolve(safe(id.domain()) + ".idx");
			MessageTree tree = Files.exists(index) ? scan(index, id, messageId) : null;
			return tree == null ? scanAll(dir, id, messageId) : tree;
		} catch (Exception e) {
			log.warn("Find logview {} failed: {}", messageId, e.getMessage());
			return null;
		}
	}

	@Scheduled(fixedDelay = 3600_000)
	public void cleanup() {
		try {
			Path root = Path.of(properties.getLogviewDir());
			if (!Files.exists(root)) {
				return;
			}
			LocalDateTime expire = LocalDateTime.now().minusHours(properties.getLogviewKeepHours());
			try (var stream = Files.list(root)) {
				stream.filter(Files::isDirectory).forEach(dir -> {
					try {
						LocalDateTime hour = LocalDateTime.parse(dir.getFileName().toString(), HOUR);
						if (hour.isBefore(expire)) {
							try (var files = Files.walk(dir)) {
								files.sorted((a, b) -> b.compareTo(a)).forEach(path -> {
									try {
										Files.deleteIfExists(path);
									} catch (IOException ignored) {
									}
								});
							}
						}
					} catch (Exception ignored) {
					}
				});
			}
		} catch (Exception e) {
			log.warn("Cleanup logview failed: {}", e.getMessage());
		}
	}

	private MessageTree scanAll(Path dir, MessageId id, String messageId) throws IOException {
		if (!Files.isDirectory(dir)) {
			return null;
		}
		try (var stream = Files.list(dir)) {
			for (Path index : stream.filter(path -> path.getFileName().toString().endsWith(".idx")).toList()) {
				MessageTree tree = scan(index, id, messageId);
				if (tree != null) {
					return tree;
				}
			}
		}
		return null;
	}

	/**
	 * 同一个 messageId 有多条时取最后写入的一条。
	 */
	private MessageTree scan(Path index, MessageId id, String messageId) throws IOException {
		String prefix = messageId + "\t";
		String offset = null;
		try (BufferedReader reader = Files.newBufferedReader(index, StandardCharsets.UTF_8)) {
			for (String line = reader.readLine(); line != null; line = reader.readLine()) {
				if (line.startsWith(prefix)) {
					offset = line.substring(prefix.length());
				}
			}
		}
		if (offset == null) {
			return null;
		}
		try (RandomAccessFile raf = new RandomAccessFile(index.resolveSibling(index.getFileName().toString().replace(".idx", ".dat")).toFile(), "r")) {
			raf.seek(Long.parseLong(offset));
			byte[] packet = new byte[raf.readInt()];
			raf.readFully(packet);
			return codecHandler.decode(packet, id.hour() * 3600_000L + 1800_000L);
		}
	}

	private String hourKey(MessageId id) {
		return LocalDateTime.ofInstant(Instant.ofEpochMilli(id.hour() * 3600_000L), ZoneId.systemDefault()).format(HOUR);
	}

	private String safe(String domain) {
		if (domain == null || domain.isBlank()) {
			return "unknown";
		}
		return domain.replaceAll("[^a-zA-Z0-9._-]", "_");
	}

	/**
	 * 格式是 {@code domain-ipHex-hour-index}，domain 自己可以含连字符，hour 是 Unix 小时数。
	 */
	private record MessageId(String domain, long hour) {
		static MessageId parse(String messageId) {
			String[] parts = messageId.split("-");
			if (parts.length < 4) {
				return null;
			}
			try {
				String tail = "-" + parts[parts.length - 3] + "-" + parts[parts.length - 2] + "-" + parts[parts.length - 1];
				return new MessageId(messageId.substring(0, messageId.length() - tail.length()), Long.parseLong(parts[parts.length - 2]));
			} catch (NumberFormatException e) {
				return null;
			}
		}
	}
}
