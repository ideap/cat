package com.dianping.cat.server.ingest;

import com.dianping.cat.server.config.CatProperties;
import jakarta.annotation.PostConstruct;
import jakarta.annotation.PreDestroy;
import org.slf4j.Logger;
import org.slf4j.LoggerFactory;
import org.springframework.stereotype.Component;

import java.io.ByteArrayOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.net.InetSocketAddress;
import java.net.ServerSocket;
import java.net.Socket;
import java.net.URI;
import java.nio.charset.StandardCharsets;
import java.util.Locale;
import java.util.concurrent.atomic.AtomicBoolean;

@Component
public class LenientHttpGateway {
	private static final Logger log = LoggerFactory.getLogger(LenientHttpGateway.class);
	private final CatProperties properties;
	private final AtomicBoolean running = new AtomicBoolean();
	private ServerSocket serverSocket;

	public LenientHttpGateway(CatProperties properties) {
		this.properties = properties;
	}

	@PostConstruct
	public void start() throws IOException {
		serverSocket = new ServerSocket();
		serverSocket.setReuseAddress(true);
		serverSocket.bind(new InetSocketAddress(properties.getAdvertiseHttpPort()));
		running.set(true);
		Thread.ofPlatform().name("cat-http-gateway").start(this::acceptLoop);
		log.info("CAT HTTP gateway started on {}", properties.getAdvertiseHttpPort());
	}

	@PreDestroy
	public void stop() {
		running.set(false);
		try {
			if (serverSocket != null) {
				serverSocket.close();
			}
		} catch (IOException ignored) {
		}
	}

	private void acceptLoop() {
		while (running.get()) {
			try {
				Socket client = serverSocket.accept();
				Thread.startVirtualThread(() -> handle(client));
			} catch (IOException e) {
				if (running.get()) {
					log.warn("HTTP gateway accept failed: {}", e.getMessage());
				}
			}
		}
	}

	private void handle(Socket client) {
		try (client; Socket backend = new Socket()) {
			client.setSoTimeout(15000);
			byte[] header = readHeader(client.getInputStream());
			if (header.length == 0) {
				return;
			}
			byte[] rewritten = rewrite(header);
			int contentLength = contentLength(rewritten);
			byte[] body = contentLength > 0 ? client.getInputStream().readNBytes(contentLength) : new byte[0];
			backend.connect(new InetSocketAddress("127.0.0.1", properties.getInternalHttpPort()), 3000);
			backend.setSoTimeout(15000);
			OutputStream out = backend.getOutputStream();
			out.write(rewritten);
			out.write(body);
			out.flush();
			backend.shutdownOutput();
			client.getOutputStream().write(backend.getInputStream().readAllBytes());
			client.getOutputStream().flush();
		} catch (Exception e) {
			log.debug("HTTP gateway connection closed: {}", e.getMessage());
		}
	}

	private byte[] readHeader(InputStream in) throws IOException {
		ByteArrayOutputStream out = new ByteArrayOutputStream();
		int state = 0;
		while (state < 4) {
			int b = in.read();
			if (b < 0) {
				break;
			}
			out.write(b);
			if ((state == 0 || state == 2) && b == '\r') {
				state++;
			} else if ((state == 1 || state == 3) && b == '\n') {
				state++;
			} else {
				state = b == '\r' ? 1 : 0;
			}
		}
		return out.toByteArray();
	}

	byte[] rewrite(byte[] header) {
		String text = new String(header, StandardCharsets.ISO_8859_1);
		String[] lines = text.split("\r\n", -1);
		if (lines.length == 0) {
			return header;
		}
		String[] parts = lines[0].split(" ");
		if (parts.length >= 2) {
			String method = parts[0].toUpperCase(Locale.ROOT);
			String target = parts[1];
			if (target.startsWith("http://") || target.startsWith("https://")) {
				try {
					URI uri = URI.create(target);
					target = uri.getRawPath() + (uri.getRawQuery() == null ? "" : "?" + uri.getRawQuery());
				} catch (Exception ignored) {
				}
			}
			String version = parts.length >= 3 ? parts[2] : "HTTP/1.0";
			lines[0] = method + " " + target + " " + version;
		}
		int headerEnd = lines.length;
		while (headerEnd > 1 && lines[headerEnd - 1].isEmpty()) {
			headerEnd--;
		}
		StringBuilder sb = new StringBuilder();
		boolean hasHost = false;
		boolean hasConnection = false;
		for (int i = 0; i < headerEnd; i++) {
			String line = lines[i];
			if (i > 0 && !line.isEmpty() && !line.contains(":") && line.regionMatches(true, 0, "Host", 0, 4)) {
				line = "Host:" + line.substring(4);
			}
			if (i > 0 && line.regionMatches(true, 0, "Host:", 0, 5)) {
				hasHost = true;
			}
			if (i > 0 && line.regionMatches(true, 0, "Connection:", 0, 11)) {
				line = "Connection: close";
				hasConnection = true;
			}
			sb.append(line).append("\r\n");
		}
		if (!hasHost) {
			sb.append("Host: 127.0.0.1\r\n");
		}
		if (!hasConnection) {
			sb.append("Connection: close\r\n");
		}
		sb.append("\r\n");
		return sb.toString().getBytes(StandardCharsets.ISO_8859_1);
	}

	int contentLength(byte[] header) {
		String text = new String(header, StandardCharsets.ISO_8859_1);
		for (String line : text.split("\r\n")) {
			if (line.regionMatches(true, 0, "Content-Length:", 0, 15)) {
				try {
					return Integer.parseInt(line.substring(15).trim());
				} catch (NumberFormatException e) {
					return 0;
				}
			}
		}
		return 0;
	}
}
