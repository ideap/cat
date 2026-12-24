package com.dianping.cat.server.logview;

import com.dianping.cat.server.codec.CodecHandler;
import com.dianping.cat.server.codec.MessageTree;
import com.dianping.cat.server.config.CatProperties;
import jakarta.annotation.PostConstruct;
import org.slf4j.Logger;
import org.slf4j.LoggerFactory;
import org.springframework.scheduling.annotation.Scheduled;
import org.springframework.stereotype.Component;

import java.io.IOException;
import java.io.RandomAccessFile;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.time.Instant;
import java.time.LocalDateTime;
import java.time.ZoneId;
import java.time.format.DateTimeFormatter;
import java.util.Map;
import java.util.concurrent.ConcurrentHashMap;

@Component
public class LogviewStore {
	private static final Logger log = LoggerFactory.getLogger(LogviewStore.class);
	private static final DateTimeFormatter HOUR = DateTimeFormatter.ofPattern("yyyyMMddHH");
	private final CatProperties properties;
	private final CodecHandler codecHandler = new CodecHandler();
	private final Map<String, String> memoryIndex = new ConcurrentHashMap<>();

	public LogviewStore(CatProperties properties) {
		this.properties = properties;
	}

	@PostConstruct
	public void init() throws IOException {
		Files.createDirectories(Path.of(properties.getLogviewDir()));
	}

	public synchronized void store(MessageTree tree) {
		try {
			String hour = hourOf(tree);
			String domain = safe(tree.getDomain());
			Path dir = Path.of(properties.getLogviewDir(), hour);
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
				memoryIndex.put(tree.getMessageId(), hour + "/" + domain + "/" + offset);
			}
		} catch (Exception e) {
			log.warn("Store logview failed: {}", e.getMessage());
		}
	}

	public MessageTree find(String messageId) {
		String loc = memoryIndex.get(messageId);
		if (loc != null) {
			MessageTree tree = read(loc);
			if (tree != null) {
				return tree;
			}
		}
		return scan(messageId);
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

	private MessageTree scan(String messageId) {
		String[] parts = messageId.split("-");
		if (parts.length < 4) {
			return null;
		}
		try {
			long hour = Long.parseLong(parts[parts.length - 2]);
			int last = messageId.lastIndexOf('-');
			int second = messageId.lastIndexOf('-', last - 1);
			int third = messageId.lastIndexOf('-', second - 1);
			String domain = third > 0 ? messageId.substring(0, third) : parts[0];
			String hourKey = LocalDateTime.ofInstant(Instant.ofEpochMilli(hour * 3600_000L), ZoneId.systemDefault()).format(HOUR);
			Path index = Path.of(properties.getLogviewDir(), hourKey, safe(domain) + ".idx");
			if (Files.exists(index)) {
				for (String line : Files.readAllLines(index, StandardCharsets.UTF_8)) {
					int tab = line.indexOf('\t');
					if (tab > 0 && messageId.equals(line.substring(0, tab))) {
						return read(hourKey + "/" + safe(domain) + "/" + line.substring(tab + 1));
					}
				}
			}
			return scanAll(messageId, hourKey);
		} catch (Exception ignored) {
		}
		return null;
	}

	private MessageTree scanAll(String messageId, String hourKey) throws IOException {
		Path dir = Path.of(properties.getLogviewDir(), hourKey);
		if (!Files.isDirectory(dir)) {
			return null;
		}
		try (var stream = Files.list(dir)) {
			for (Path index : stream.filter(path -> path.getFileName().toString().endsWith(".idx")).toList()) {
				for (String line : Files.readAllLines(index, StandardCharsets.UTF_8)) {
					int tab = line.indexOf('\t');
					if (tab > 0 && messageId.equals(line.substring(0, tab))) {
						String domain = index.getFileName().toString().replace(".idx", "");
						return read(hourKey + "/" + domain + "/" + line.substring(tab + 1));
					}
				}
			}
		}
		return null;
	}

	private MessageTree read(String loc) {
		try {
			String[] parts = loc.split("/");
			Path data = Path.of(properties.getLogviewDir(), parts[0], parts[1] + ".dat");
			long offset = Long.parseLong(parts[2]);
			try (RandomAccessFile raf = new RandomAccessFile(data.toFile(), "r")) {
				raf.seek(offset);
				int length = raf.readInt();
				byte[] packet = new byte[length];
				raf.readFully(packet);
				return codecHandler.decode(packet);
			}
		} catch (Exception e) {
			return null;
		}
	}

	private String hourOf(MessageTree tree) {
		long ts = tree.getMessage() != null ? tree.getMessage().getTimestamp() : System.currentTimeMillis();
		if (ts <= 0) {
			ts = System.currentTimeMillis();
		}
		return LocalDateTime.ofInstant(Instant.ofEpochMilli(ts), ZoneId.systemDefault()).format(HOUR);
	}

	private String safe(String domain) {
		if (domain == null || domain.isBlank()) {
			return "unknown";
		}
		return domain.replaceAll("[^a-zA-Z0-9._-]", "_");
	}
}
