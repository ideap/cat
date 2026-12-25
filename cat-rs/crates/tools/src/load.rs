use std::io::Write;
use std::net::TcpStream;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, ensure};
use serde::Deserialize;

use crate::http::Backend;

#[derive(clap::Args)]
pub struct Args {
    #[arg(long, default_value = "127.0.0.1:2280")]
    tcp: String,
    #[arg(long, default_value = "http://127.0.0.1:8080")]
    http: Backend,
    /// 连接数，每条连接是一个应用
    #[arg(long, default_value_t = 30, value_parser = clap::value_parser!(u32).range(1..))]
    conns: u32,
    /// 每条连接发送的帧数
    #[arg(long, default_value_t = 20_000)]
    frames: u32,
    /// 所有连接合计每秒发送的帧数，不设就尽快发送
    #[arg(long, value_parser = clap::value_parser!(u32).range(1..))]
    rate: Option<u32>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Overview {
    received: u64,
    lost: u64,
    /// Java 版没有这个字段。
    logview_dropped: Option<u64>,
}

const STALLED: Duration = Duration::from_secs(10);

pub fn run(args: &Args) -> anyhow::Result<()> {
    let overview = || args.http.get::<Overview>("/api/overview", &[]);
    let before = overview()?;
    let total = u64::from(args.conns) * u64::from(args.frames);
    let started = Instant::now();
    let senders: Vec<_> = (0..args.conns)
        .map(|conn| {
            let (tcp, frames, rate) = (args.tcp.clone(), args.frames, args.rate.map(|r| f64::from(r) / f64::from(args.conns)));
            std::thread::spawn(move || send(&tcp, conn, frames, rate))
        })
        .collect();
    // 连接保持到服务端收完，避免关闭连接影响结果。
    let _connections = senders.into_iter().map(|s| s.join().expect("sender panicked")).collect::<anyhow::Result<Vec<_>>>()?;
    let (mut seen, mut progress) = (0, Instant::now());
    let after = loop {
        let now = overview()?;
        let handled = (now.received + now.lost).saturating_sub(before.received + before.lost);
        if handled >= total {
            break now;
        }
        if handled > seen {
            (seen, progress) = (handled, Instant::now());
        }
        ensure!(progress.elapsed() < STALLED, "发送 {total} 帧，服务端只处理了 {handled} 帧");
        std::thread::sleep(Duration::from_millis(20));
    };
    let elapsed = started.elapsed().as_secs_f64();
    let lost = after.lost - before.lost;
    let dropped = after.logview_dropped.map_or("无此指标".into(), |d| (d - before.logview_dropped.unwrap_or(0)).to_string());
    println!("帧数 {total}  耗时 {elapsed:.2} 秒  {:.0} 帧/秒  lost {lost}  logviewDropped {dropped}", total as f64 / elapsed);
    ensure!(lost == 0, "服务端丢失 {lost} 帧");
    Ok(())
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).expect("clock after 1970").as_millis() as u64
}

fn send(tcp: &str, conn: u32, frames: u32, rate: Option<f64>) -> anyhow::Result<TcpStream> {
    let mut stream = TcpStream::connect(tcp).with_context(|| format!("连接 {tcp} 失败"))?;
    let started = Instant::now();
    let mut buffer = Vec::with_capacity(128 * 1024);
    let mut sent = 0;
    while sent < frames {
        let due = rate.map_or(frames, |r| frames.min((started.elapsed().as_secs_f64() * r) as u32 + 1));
        let now = now_ms();
        while sent < due && buffer.len() < 64 * 1024 {
            encode(&mut buffer, conn, sent, now);
            sent += 1;
        }
        stream.write_all(&buffer)?;
        buffer.clear();
        if rate.is_some() && sent >= due {
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    Ok(stream)
}

fn varint(out: &mut Vec<u8>, mut value: u64) {
    while value >= 0x80 {
        out.push(value as u8 | 0x80);
        value >>= 7;
    }
    out.push(value as u8);
}

fn string(out: &mut Vec<u8>, text: &str) {
    varint(out, text.len() as u64);
    out.extend_from_slice(text.as_bytes());
}

/// 1 个 URL 事务，含 8 个 SQL 子事务和 8 个 Event，约 690 字节。
fn encode(out: &mut Vec<u8>, conn: u32, index: u32, now: u64) {
    let start = out.len();
    out.extend_from_slice(b"\0\0\0\0NT1");
    let domain = format!("load-{conn:02}");
    // messageId 带进程号，同一小时内重复压测也不会撞号。
    let id = format!("{domain}-7f000001.{}-{}-{index}", std::process::id(), now / 3_600_000);
    for field in [domain.as_str(), "load-host", "127.0.0.1", "main", "1", "http-exec-1", &id, "", "", ""] {
        string(out, field);
    }
    out.push(b't');
    varint(out, now);
    string(out, "URL");
    string(out, &format!("/load/api{}", index % 10));
    for child in 0..8 {
        out.push(b't');
        varint(out, now);
        string(out, "SQL");
        string(out, &format!("order.select{child}"));
        out.push(b'T');
        string(out, "0");
        string(out, &format!("id={}", index % 1000));
        varint(out, 500 + u64::from(index % 5000));
    }
    for child in 0..8 {
        out.push(b'E');
        varint(out, now);
        string(out, "SQL.Method");
        string(out, &format!("Select{child}"));
        string(out, "0");
        string(out, "jdbc");
    }
    out.push(b'T');
    string(out, "0");
    string(out, "");
    varint(out, 5000 + u64::from(index % 20_000));
    let length = (out.len() - start - 4) as u32;
    out[start..start + 4].copy_from_slice(&length.to_be_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame;
    use bytes::BytesMut;
    use cat_protocol::{Kind, MessageId, decode};
    use std::io::Read;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{Arc, Mutex};

    #[test]
    fn frames_decode() {
        let mut out = Vec::new();
        encode(&mut out, 3, 12_345, 1_798_164_166_000);
        assert!((660..=720).contains(&out.len()), "{}", out.len());
        let mut buf = BytesMut::from(&out[..]);
        let frame = frame::split(&mut buf).unwrap().unwrap();
        assert!(buf.is_empty());
        let tree = decode(&frame[4..], 0, chrono_tz::UTC).unwrap();
        assert_eq!(tree.domain, "load-03");
        let id = MessageId::parse(&tree.message_id).unwrap();
        assert_eq!((id.domain, id.hour, id.index), ("load-03", 499_490, 12_345));
        let count = |kind| tree.messages.iter().filter(|m| m.kind == kind).count();
        assert_eq!((count(Kind::Transaction), count(Kind::Event)), (9, 8));
    }

    /// 计帧的假后端，每 `lose_every` 帧算一次丢失。
    fn backend(lose_every: u64) -> (String, Backend, Arc<Mutex<Vec<Instant>>>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let tcp = listener.local_addr().unwrap().to_string();
        let handled = Arc::new(AtomicU64::new(0));
        let times = Arc::new(Mutex::new(Vec::new()));
        let (counter, stamps) = (handled.clone(), times.clone());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let (mut stream, counter, stamps) = (stream.unwrap(), counter.clone(), stamps.clone());
                std::thread::spawn(move || {
                    let mut head = [0; 4];
                    while stream.read_exact(&mut head).is_ok() {
                        stream.read_exact(&mut vec![0; u32::from_be_bytes(head) as usize]).unwrap();
                        counter.fetch_add(1, Ordering::Relaxed);
                        stamps.lock().unwrap().push(Instant::now());
                    }
                });
            }
        });
        let http = crate::http::tests::serve(move |_| {
            let handled = handled.load(Ordering::Relaxed);
            let lost = handled / lose_every;
            format!(r#"{{"code":0,"message":"ok","data":{{"received":{},"lost":{lost}}}}}"#, handled - lost)
        });
        (tcp, http, times)
    }

    #[test]
    fn waits_until_everything_is_received() {
        let (tcp, http, times) = backend(u64::MAX);
        run(&Args { tcp, http, conns: 3, frames: 500, rate: None }).unwrap();
        assert_eq!(times.lock().unwrap().len(), 1500);
    }

    #[test]
    fn lost_frames_fail_the_run() {
        let (tcp, http, _) = backend(100);
        assert!(run(&Args { tcp, http, conns: 1, frames: 200, rate: None }).unwrap_err().to_string().contains("丢失 2 帧"));
    }

    #[test]
    fn rate_is_shared_by_all_connections() {
        let (tcp, http, times) = backend(u64::MAX);
        let started = Instant::now();
        run(&Args { tcp, http, conns: 2, frames: 100, rate: Some(400) }).unwrap();
        assert!(started.elapsed() >= Duration::from_millis(450));
        assert_eq!(times.lock().unwrap().len(), 200);
    }
}
