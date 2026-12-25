package com.dianping.cat.server.ingest;

import com.dianping.cat.server.codec.CodecHandler;
import com.dianping.cat.server.codec.MessageTree;
import com.dianping.cat.server.config.CatProperties;
import jakarta.annotation.PostConstruct;
import jakarta.annotation.PreDestroy;
import org.slf4j.Logger;
import org.slf4j.LoggerFactory;
import org.springframework.context.annotation.DependsOn;
import org.springframework.stereotype.Component;

import java.io.DataInputStream;
import java.io.IOException;
import java.net.InetSocketAddress;
import java.net.ServerSocket;
import java.net.Socket;
import java.net.SocketTimeoutException;
import java.util.Set;
import java.util.concurrent.ConcurrentHashMap;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.concurrent.atomic.AtomicLong;

/**
 * 依赖 reportFlushTask，停机时才会先收完消息再落库。
 */
@Component
@DependsOn("reportFlushTask")
public class TcpMessageServer {
	private static final Logger log = LoggerFactory.getLogger(TcpMessageServer.class);
	private static final int IDLE_POLL_MS = 200;
	private static final long DRAIN_MS = 2000;
	private final CatProperties properties;
	private final MessageConsumer consumer;
	private final CodecHandler codecHandler = new CodecHandler();
	private final AtomicBoolean running = new AtomicBoolean();
	private final AtomicLong received = new AtomicLong();
	private final AtomicLong lost = new AtomicLong();
	private final Set<Socket> connections = ConcurrentHashMap.newKeySet();
	private volatile long drainDeadline;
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
		drainDeadline = System.currentTimeMillis() + DRAIN_MS;
		running.set(false);
		try {
			if (serverSocket != null) {
				serverSocket.close();
			}
			while (!connections.isEmpty() && System.currentTimeMillis() < drainDeadline + IDLE_POLL_MS) {
				Thread.sleep(20);
			}
			for (Socket socket : connections) {
				socket.close();
			}
		} catch (IOException ignored) {
		} catch (InterruptedException e) {
			Thread.currentThread().interrupt();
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
				connections.add(socket);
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
			while (running.get() || System.currentTimeMillis() < drainDeadline) {
				int first = readFirstByte(socket, in);
				if (first < 0) {
					break;
				}
				int length = (first << 24) | (in.readUnsignedByte() << 16) | in.readUnsignedShort();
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
		} finally {
			connections.remove(socket);
		}
	}

	/**
	 * 只在帧边界设置读超时，停机后连接空闲就返回 -1，不会截断正在接收的帧。
	 */
	private int readFirstByte(Socket socket, DataInputStream in) throws IOException {
		socket.setSoTimeout(IDLE_POLL_MS);
		while (true) {
			try {
				int first = in.read();
				socket.setSoTimeout(0);
				return first;
			} catch (SocketTimeoutException e) {
				if (!running.get()) {
					return -1;
				}
			}
		}
	}
}
