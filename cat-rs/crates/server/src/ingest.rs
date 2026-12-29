use std::io;
use std::net::SocketAddr;
use std::sync::atomic::Ordering;
use std::time::Duration;

use bytes::{Bytes, BytesMut};
use cat_protocol::{DecodeError, MessageTree, decode};
use socket2::{SockRef, TcpKeepalive};
use tokio::io::AsyncReadExt;
use tokio::net::{TcpListener, TcpStream};
use tokio::time::{Instant, sleep, timeout_at};
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

use crate::app::AppState;
use crate::time::{HOUR_MS, hour_of, now_ms};

const MAX_FRAME: usize = 16 * 1024 * 1024;
const READ_BYTES: usize = 64 * 1024;
const MAX_FUTURE_MS: i64 = 10 * 60 * 1000;
const DRAIN_IDLE: Duration = Duration::from_millis(200);
const DRAIN_TOTAL: Duration = Duration::from_secs(2);

/// 返回 `None` 表示消息时间超出允许范围，整棵树丢弃。
pub fn report_hour(tree: &MessageTree<'_>, now_ms: i64, late_hours: i64) -> Option<i64> {
    let time = tree.messages.first().map(|m| m.timestamp_ms).filter(|t| *t > 0).unwrap_or(now_ms);
    (now_ms - late_hours * HOUR_MS..=now_ms + MAX_FUTURE_MS).contains(&time).then(|| hour_of(time))
}

pub async fn serve_tcp(listener: TcpListener, app: AppState, shutdown: CancellationToken, tracker: TaskTracker) {
    loop {
        let accepted = tokio::select! {
            () = shutdown.cancelled() => return,
            accepted = listener.accept() => accepted,
        };
        match accepted {
            Ok((stream, peer)) => {
                if let Err(error) = configure(&stream) {
                    tracing::warn!(%peer, "设置套接字参数失败: {error}");
                }
                tracker.spawn(Connection { app: app.clone(), peer, failures: 0 }.serve(stream, shutdown.clone()));
            }
            Err(error) => {
                tracing::warn!("接受 TCP 连接失败: {error}");
                // 文件描述符耗尽时会立刻再次失败，等一下避免空转。
                sleep(Duration::from_millis(50)).await;
            }
        }
    }
}

fn configure(stream: &TcpStream) -> io::Result<()> {
    stream.set_nodelay(true)?;
    let keepalive = TcpKeepalive::new().with_time(Duration::from_secs(60)).with_interval(Duration::from_secs(15)).with_retries(4);
    SockRef::from(stream).set_tcp_keepalive(&keepalive)
}

struct Connection {
    app: AppState,
    peer: SocketAddr,
    failures: u64,
}

impl Connection {
    async fn serve(mut self, mut stream: TcpStream, shutdown: CancellationToken) {
        let buf = BytesMut::with_capacity(READ_BYTES);
        self.app.with_stats(|s| s.connections += 1);
        self.read_frames(&mut stream, buf, shutdown).await;
        self.app.with_stats(|s| s.connections -= 1);
    }

    async fn read_frames(&mut self, stream: &mut TcpStream, mut buf: BytesMut, shutdown: CancellationToken) {
        let mut drain_until: Option<Instant> = None;
        loop {
            while let Some(prefix) = buf.first_chunk::<4>() {
                let len = u32::from_be_bytes(*prefix) as usize;
                if len == 0 || len > MAX_FRAME {
                    self.app.counters.lost_decode.fetch_add(1, Ordering::Relaxed);
                    self.report_failure("帧长度不合法，关闭连接");
                    return;
                }
                if buf.len() < len + 4 {
                    break;
                }
                let frame = buf.split_to(len + 4);
                self.handle_frame(&frame);
            }
            buf.reserve(READ_BYTES);
            let read = match drain_until {
                None => tokio::select! {
                    () = shutdown.cancelled() => {
                        drain_until = Some(Instant::now() + DRAIN_TOTAL);
                        continue;
                    }
                    read = stream.read_buf(&mut buf) => read,
                },
                Some(end) if Instant::now() < end => match timeout_at(end.min(Instant::now() + DRAIN_IDLE), stream.read_buf(&mut buf)).await {
                    Ok(read) => read,
                    Err(_) => return,
                },
                Some(_) => return,
            };
            if !matches!(read, Ok(1..)) {
                return;
            }
        }
    }

    fn handle_frame(&mut self, frame: &[u8]) {
        let now = now_ms();
        let counters = &self.app.counters;
        let tree = match decode(&frame[4..], self.app.settings.timezone) {
            Ok(tree) => tree,
            Err(error) => {
                counters.lost_decode.fetch_add(1, Ordering::Relaxed);
                match error {
                    // 这个错误带着原始字段，可能是消息内容。
                    DecodeError::Text(_) => self.report_failure("解码失败: bad text field"),
                    error => self.report_failure(&format!("解码失败: {error}")),
                }
                return;
            }
        };
        let Some(hour) = report_hour(&tree, now, self.app.settings.late_hours) else {
            counters.lost_time.fetch_add(1, Ordering::Relaxed);
            self.report_failure("消息时间超出允许范围");
            return;
        };
        let config = self.app.runtime();
        let ops = self.app.ops();
        if !ops.blocked_domains.is_empty() && ops.blocked_domains.contains(crate::report::service::normalize_domain(&tree.domain)) {
            self.app.with_stats(|s| s.blocked += 1);
            return;
        }
        self.app.with_stats(|s| {
            s.count(now, Some(&tree.domain), frame.len() as u64);
            s.delay(now, tree.messages.first().map_or(0, |m| m.timestamp_ms));
        });
        self.app.reports.apply(hour, &tree, config.long_transaction_ms);
        if !tree.message_id.is_empty() {
            // 必须复制：切片会让整块读缓冲留在 Logview 队列里，而队列上限只按帧长计算。
            self.app.logview.offer(&tree.message_id, Bytes::copy_from_slice(frame), hour_of(now), config.logview_keep_hours);
        }
        counters.received.fetch_add(1, Ordering::Relaxed);
    }

    fn report_failure(&mut self, error: &str) {
        self.failures += 1;
        self.app.with_stats(|s| s.count(now_ms(), None, 0));
        if self.failures % 1000 == 1 {
            tracing::warn!(peer = %self.peer, failures = self.failures, "{error}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cat_protocol::{Kind, Message};

    #[test]
    fn report_hour_follows_the_first_message() {
        let now = 1_798_164_166_000;
        let hour_at = |timestamp_ms: i64| {
            let first = Message { kind: Kind::Event, depth: 0, timestamp_ms, mtype: "".into(), name: "".into(), status: "0".into(), data: "".into(), duration_us: 0 };
            let second = Message { timestamp_ms: now, ..first.clone() };
            report_hour(&MessageTree { messages: vec![first, second], ..Default::default() }, now, 24)
        };
        let oldest = now - 24 * HOUR_MS;
        let newest = now + MAX_FUTURE_MS;
        assert_eq!((hour_at(now - HOUR_MS), hour_at(oldest), hour_at(newest)), (Some(499_489), Some(499_466), Some(499_490)));
        assert_eq!((hour_at(oldest - 1), hour_at(newest + 1), hour_at(i64::MAX)), (None, None, None));
        assert_eq!((hour_at(0), hour_at(-1)), (Some(499_490), Some(499_490)));
        assert_eq!(report_hour(&MessageTree::default(), now, 24), Some(499_490));
    }

    #[test]
    fn pt1_shanghai_afternoon_stays_inside_the_time_window() {
        let received = 1_798_191_720_000; // 2026-12-25 17:42 Asia/Shanghai
        let payload = b"PT1\td\th\ti\tg\t1\tn\tid\tnull\tnull\tnull\nE2026-12-25 10:02:46.18\tt\tn\t0\t\t\n";
        let tree = cat_protocol::decode(payload, chrono_tz::Asia::Shanghai).unwrap();
        assert_eq!(tree.messages[0].timestamp_ms, 1_798_164_166_180);
        assert_eq!(report_hour(&tree, received, 24), Some(499_490));
        let mut misread = tree.messages[0].clone();
        misread.timestamp_ms = 1_798_192_966_180; // 若把 10:02 当成 UTC，会落到未来约 20 分钟
        assert_eq!(report_hour(&MessageTree { messages: vec![misread], ..Default::default() }, received, 24), None);
    }
}
