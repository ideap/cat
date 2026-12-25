//! 集成测试共用：临时数据库、真实启动的服务、NT1 帧。每个测试文件只用到其中一部分。
#![allow(dead_code)]

use std::net::{Ipv4Addr, SocketAddr};
use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use cat_server::app::{AppState, Server};
use cat_server::config::Settings;
use cat_server::db::Database;
use cat_server::time::{hour_of, now_ms};
use serde_json::Value;
use sqlx::{AssertSqlSafe, MySqlPool};
use tokio::io::AsyncWriteExt;
use tokio::net::TcpStream;
use tokio::task::JoinHandle;
use tokio::time::{sleep, timeout};
use tokio_util::sync::CancellationToken;

pub const SAMPLES: [&str; 11] =
    ["java-sql-root", "java-event-batch", "java-tx-batch", "java-trace", "py-t1", "py-metric", "py-tx-batch", "pt1-t1", "pt1-tab", "pt1-atomic", "pt1-utc-after"];
pub const SAMPLE_HOUR: i64 = 499_490;

pub struct TestDatabase {
    pub admin: MySqlPool,
    pub name: String,
    pub url: String,
}

impl TestDatabase {
    pub async fn create() -> Option<Self> {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let Ok(url) = std::env::var("CAT_TEST_DATABASE_URL") else {
            println!("跳过：没有设置 CAT_TEST_DATABASE_URL");
            return None;
        };
        let name = format!("cat_test_rt_{}_{}_{}", std::process::id(), now_ms(), NEXT.fetch_add(1, Ordering::Relaxed));
        let admin = MySqlPool::connect(&url).await.unwrap();
        sqlx::query(AssertSqlSafe(format!("CREATE DATABASE `{name}`"))).execute(&admin).await.unwrap();
        let url = format!("{}/{name}", url.rsplit_once('/').unwrap().0);
        Some(Self { admin, name, url })
    }

    pub fn open(&self) -> Database {
        Database::connect_lazy(&self.url, chrono_tz::Asia::Shanghai).unwrap()
    }

    pub async fn drop(self) {
        sqlx::query(AssertSqlSafe(format!("DROP DATABASE `{}`", self.name))).execute(&self.admin).await.unwrap();
    }
}

pub struct Running {
    pub app: AppState,
    pub addr: SocketAddr,
    pub http: SocketAddr,
    pub shutdown: CancellationToken,
    pub task: JoinHandle<anyhow::Result<()>>,
}

impl Running {
    /// 刷盘间隔默认一小时，由测试自己决定何时刷盘。
    pub async fn start(database_url: &str, logview: &Path, adjust: impl FnOnce(&mut Settings)) -> Self {
        let vars = [("CAT_DATABASE_URL", database_url), ("CAT_LOGVIEW_DIR", logview.to_str().unwrap()), ("CAT_FLUSH_INTERVAL_MS", "3600000")];
        let mut settings = Settings::from_lookup(|name| vars.iter().find(|(n, _)| *n == name).map(|(_, v)| (*v).to_owned())).unwrap();
        settings.tcp_port = 0;
        settings.http_port = 0;
        adjust(&mut settings);
        let server = Server::start(settings).await.unwrap();
        let local = |addr: SocketAddr| (Ipv4Addr::LOCALHOST, addr.port()).into();
        let (app, addr, http, shutdown) = (server.app.clone(), local(server.tcp_addr), local(server.http_addr), CancellationToken::new());
        let task = tokio::spawn(server.run(shutdown.clone()));
        Self { app, addr, http, shutdown, task }
    }

    pub async fn connect(&self) -> TcpStream {
        let stream = TcpStream::connect(self.addr).await.unwrap();
        stream.set_nodelay(true).unwrap();
        stream
    }

    pub async fn send(&self, frames: &[Vec<u8>]) {
        self.connect().await.write_all(&frames.concat()).await.unwrap();
    }

    /// `(received, lost_decode, lost_time)`
    pub fn counts(&self) -> (u64, u64, u64) {
        let c = &self.app.counters;
        (c.received.load(Ordering::Relaxed), c.lost_decode.load(Ordering::Relaxed), c.lost_time.load(Ordering::Relaxed))
    }

    pub async fn wait_for(&self, expected: (u64, u64, u64)) {
        let done = timeout(Duration::from_secs(10), async {
            while self.counts() != expected {
                sleep(Duration::from_millis(5)).await;
            }
        });
        assert!(done.await.is_ok(), "{:?} != {expected:?}", self.counts());
    }

    pub async fn stop(self) -> Duration {
        let started = Instant::now();
        self.shutdown.cancel();
        self.task.await.unwrap().unwrap();
        started.elapsed()
    }
}

pub fn sample(name: &str) -> Vec<u8> {
    let path = format!("{}/../protocol/tests/fixtures/{name}.hex", env!("CARGO_MANIFEST_DIR"));
    let text = std::fs::read_to_string(path).unwrap();
    text.trim().as_bytes().chunks(2).map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap()).collect()
}

pub fn varint(out: &mut Vec<u8>, mut value: u64) {
    while value >= 0x80 {
        out.push(value as u8 | 0x80);
        value >>= 7;
    }
    out.push(value as u8);
}

pub fn string(out: &mut Vec<u8>, text: &str) {
    varint(out, text.len() as u64);
    out.extend_from_slice(text.as_bytes());
}

/// 一棵只有一个成功事务 `T/n` 的 NT1 消息树，耗时 5 毫秒。
pub fn frame(domain: &str, message_id: &str, timestamp_ms: i64) -> Vec<u8> {
    let mut payload = b"NT1".to_vec();
    for text in [domain, "host", "10.0.0.1", "main", "1", "main", message_id, "", "", ""] {
        string(&mut payload, text);
    }
    payload.push(b't');
    varint(&mut payload, timestamp_ms as u64);
    string(&mut payload, "T");
    string(&mut payload, "n");
    payload.extend_from_slice(b"T\x010\0");
    varint(&mut payload, 5000);
    [&(payload.len() as u32).to_be_bytes(), payload.as_slice()].concat()
}

pub fn frames(domain: &str, from: usize, count: usize, timestamp_ms: i64) -> (Vec<String>, Vec<Vec<u8>>) {
    let ids: Vec<_> = (from..from + count).map(|i| format!("{domain}-0a000001-{}-{i}", hour_of(timestamp_ms))).collect();
    let frames = ids.iter().map(|id| frame(domain, id, timestamp_ms)).collect();
    (ids, frames)
}

pub fn count_of(report: &Value, name: &str) -> u64 {
    report["items"].as_array().unwrap().iter().find(|item| item["name"] == name).map_or(0, |item| item["count"].as_u64().unwrap())
}

/// 抓包样本的时间固定，要放宽时间范围和 Logview 保留时间。
pub fn accept_samples(settings: &mut Settings) {
    settings.late_hours = 1_000_000;
    settings.defaults.logview_keep_hours = 1_000_000;
}
