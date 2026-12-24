package com.dianping.cat.server.ingest;

import com.dianping.cat.server.codec.CodecHandler;
import com.dianping.cat.server.codec.MessageTree;
import com.dianping.cat.server.config.CatProperties;
import jakarta.annotation.PostConstruct;
import jakarta.annotation.PreDestroy;
import org.slf4j.Logger;
import org.slf4j.LoggerFactory;
import org.springframework.stereotype.Component;

import java.io.DataInputStream;
import java.io.IOException;
import java.net.InetSocketAddress;
import java.net.ServerSocket;
import java.net.Socket;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.concurrent.atomic.AtomicLong;

@Component
public class TcpMessageServer {
	private static final Logger log = LoggerFactory.getLogger(TcpMessageServer.class);
	private final CatProperties properties;
	private final MessageConsumer consumer;
	private final CodecHandler codecHandler = new CodecHandler();
	private final AtomicBoolean running = new AtomicBoolean();
	private final AtomicLong received = new AtomicLong();
	private final AtomicLong lost = new AtomicLong();
	private ServerSocket serverSocket;
	private Thread acceptThread;

	public TcpMessageServer(CatProperties properties, MessageConsumer consumer) {
		this.properties = properties;
		this.consumer = consumer;
	}

	@PostConstruct
	public void start() throws IOException {
		serverSocket = new ServerSocket();
		serverSocket.setReuseAddress(true);
		serverSocket.bind(new InetSocketAddress(properties.getTcpPort()));
		running.set(true);
		acceptThread = Thread.ofPlatform().name("cat-tcp-accept").start(this::acceptLoop);
		log.info("CAT TCP receiver started on {}", properties.getTcpPort());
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

	public long received() {
		return received.get();
	}

	public long lost() {
		return lost.get();
	}

	private void acceptLoop() {
		while (running.get()) {
			try {
				Socket socket = serverSocket.accept();
				Thread.startVirtualThread(() -> handle(socket));
			} catch (IOException e) {
				if (running.get()) {
					log.warn("TCP accept failed: {}", e.getMessage());
				}
			}
		}
	}

	private void handle(Socket socket) {
		try (socket; DataInputStream in = new DataInputStream(socket.getInputStream())) {
			while (running.get()) {
				int length = in.readInt();
				if (length <= 0 || length > 16 * 1024 * 1024) {
					lost.incrementAndGet();
					break;
				}
				byte[] packet = new byte[length + 4];
				packet[0] = (byte) ((length >>> 24) & 0xff);
				packet[1] = (byte) ((length >>> 16) & 0xff);
				packet[2] = (byte) ((length >>> 8) & 0xff);
				packet[3] = (byte) (length & 0xff);
				in.readFully(packet, 4, length);
				try {
					MessageTree tree = codecHandler.decode(packet);
					consumer.consume(tree);
					received.incrementAndGet();
				} catch (Exception e) {
					lost.incrementAndGet();
					log.warn("Decode failed from {}: {}", socket.getRemoteSocketAddress(), e.getMessage());
				}
			}
		} catch (IOException ignored) {
		}
	}
}
