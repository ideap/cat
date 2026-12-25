//! 用真实的 TCP 连接和 MySQL 测试采集、刷盘、停机和恢复。没有 `CAT_TEST_DATABASE_URL` 时跳过。
mod common;

use std::collections::HashSet;
use std::net::SocketAddr;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use cat_server::logview;
use cat_server::report::model::ReportKind;
use cat_server::report::service::FlushStats;
use cat_server::time::{HOUR_MS, hour_of, now_ms};
use common::{Running, SAMPLE_HOUR, SAMPLES, TestDatabase, accept_samples, count_of, frame, frames, sample};
use serde_json::Value;
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::{sleep, timeout};

async fn stored(db: &TestDatabase, domain: &str, hour: i64) -> Value {
    serde_json::from_str(&db.open().load_report("transaction", domain, hour).await.unwrap().expect("row exists")).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn byte_by_byte_delivery_gives_the_same_result() {
    let Some((whole_db, split_db)) = TestDatabase::create().await.zip(TestDatabase::create().await) else { return };
    let (whole_dir, split_dir) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let whole = Running::start(&whole_db.url, whole_dir.path(), accept_samples).await;
    let split = Running::start(&split_db.url, split_dir.path(), accept_samples).await;
    let bytes = SAMPLES.map(sample).concat();
    whole.connect().await.write_all(&bytes).await.unwrap();
    let mut stream = split.connect().await;
    for byte in &bytes {
        stream.write_all(&[*byte]).await.unwrap();
    }
    for server in [&whole, &split] {
        server.wait_for((11, 0, 0)).await;
    }
    let domains = whole.app.reports.domains(SAMPLE_HOUR).await;
    assert_eq!(domains, ["java-demo", "java-s01", "py-bin", "py-sample01", "py-text"]);
    assert_eq!(whole.app.reports.domains(SAMPLE_HOUR - 8).await, ["py-text-utc"]);
    assert_eq!(split.app.reports.domains(SAMPLE_HOUR).await, domains);
    for domain in &domains {
        for kind in ReportKind::ALL {
            let expected = whole.app.reports.query(kind, domain, SAMPLE_HOUR).await.unwrap();
            assert_eq!(split.app.reports.query(kind, domain, SAMPLE_HOUR).await.unwrap(), expected);
        }
    }
    whole.stop().await;
    split.stop().await;
    for dir in [&whole_dir, &split_dir] {
        assert_eq!(logview::find(dir.path(), "py-bin-ac1e0002.5479-499490-2").unwrap(), Some(sample("py-t1")));
    }
    whole_db.drop().await;
    split_db.drop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn bad_frame_is_skipped() {
    let Some(db) = TestDatabase::create().await else { return };
    let dir = TempDir::new().unwrap();
    let server = Running::start(&db.url, dir.path(), |_| {}).await;
    let mut stream = server.connect().await;
    stream.write_all(b"\0\0\0\x03NM1").await.unwrap();
    server.wait_for((0, 1, 0)).await;
    stream.write_all(&frames("app", 0, 1, now_ms()).1.concat()).await.unwrap();
    server.wait_for((1, 1, 0)).await;
    server.stop().await;
    db.drop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn bad_length_closes_the_connection() {
    let Some(db) = TestDatabase::create().await else { return };
    let dir = TempDir::new().unwrap();
    let server = Running::start(&db.url, dir.path(), |_| {}).await;
    for (index, prefix) in [[0, 0, 0, 0], [0x7f, 0xff, 0xff, 0xff], [1, 0, 0, 1]].into_iter().enumerate() {
        let mut stream = server.connect().await;
        stream.write_all(&prefix).await.unwrap();
        assert_eq!(timeout(Duration::from_secs(5), stream.read(&mut [0; 1])).await.unwrap().unwrap(), 0);
        assert_eq!(server.counts(), (0, index as u64 + 1, 0));
    }
    server.stop().await;
    db.drop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn restart_keeps_the_current_hour() {
    let Some(db) = TestDatabase::create().await else { return };
    let dir = TempDir::new().unwrap();
    let now = now_ms();
    let (mut ids, first) = frames("app", 0, 100, now);
    let server = Running::start(&db.url, dir.path(), |_| {}).await;
    let mut open = server.connect().await;
    open.write_all(&first[0]).await.unwrap();
    server.wait_for((1, 0, 0)).await;
    open.write_all(&first[1..].concat()).await.unwrap();
    // 不等服务端处理完就停机，连接也保持打开。
    let elapsed = server.stop().await;
    assert!(elapsed < Duration::from_secs(8), "{elapsed:?}");
    assert_eq!(count_of(&stored(&db, "app", hour_of(now)).await, "n"), 100);

    let server = Running::start(&db.url, dir.path(), |_| {}).await;
    let (more, second) = frames("app", 100, 50, now);
    server.send(&second).await;
    server.wait_for((50, 0, 0)).await;
    server.stop().await;
    let report = stored(&db, "app", hour_of(now)).await;
    assert_eq!((count_of(&report, "n"), report["items"][0]["sumUs"].as_u64()), (150, Some(750_000)));
    ids.extend(more);
    for id in &ids {
        assert!(logview::find(dir.path(), id).unwrap().is_some(), "{id}");
    }
    db.drop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn shutdown_does_not_wait_for_a_busy_client() {
    let Some(db) = TestDatabase::create().await else { return };
    let dir = TempDir::new().unwrap();
    let server = Running::start(&db.url, dir.path(), |_| {}).await;
    let mut stream = server.connect().await;
    let now = now_ms();
    let client = tokio::spawn(async move {
        let mut index = 0;
        while stream.write_all(&frame("app", &format!("app-0a000001-{}-{index}", hour_of(now)), now)).await.is_ok() {
            index += 1;
            sleep(Duration::from_millis(1)).await;
        }
    });
    sleep(Duration::from_millis(200)).await;
    let app = server.app.clone();
    let elapsed = server.stop().await;
    assert!((2..8).contains(&elapsed.as_secs()), "{elapsed:?}");
    client.await.unwrap();
    assert_eq!(count_of(&stored(&db, "app", hour_of(now)).await, "n"), app.counters.received.load(Ordering::Relaxed));
    db.drop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn late_message_adds_to_the_stored_hour() {
    let Some(db) = TestDatabase::create().await else { return };
    let dir = TempDir::new().unwrap();
    let last_hour = now_ms() - HOUR_MS;
    let old = r#"{"items":[{"type":"T","name":"n","count":9,"min":1,"max":7,"sum":20},{"type":"T","name":"other","count":3,"min":1,"max":1,"sum":3}]}"#;
    let seed = db.open();
    seed.ensure_schema().await.unwrap();
    // 坏掉的 event 行不能挡住 transaction。
    seed.save_reports("app", hour_of(last_hour), &[("transaction", old.into()), ("event", "{broken".into())]).await.unwrap();
    let server = Running::start(&db.url, dir.path(), |_| {}).await;
    server.send(&frames("app", 0, 1, last_hour).1).await;
    server.wait_for((1, 0, 0)).await;
    assert_eq!(server.app.reports.flush().await, FlushStats { written: 1, failed: 0 });
    let report = stored(&db, "app", hour_of(last_hour)).await;
    assert_eq!((count_of(&report, "n"), count_of(&report, "other")), (10, 3));
    let item = &report["items"][0];
    assert_eq!([&item["min"], &item["max"], &item["sum"]].map(|v| v.as_u64()), [Some(1), Some(7), Some(25)]);
    server.stop().await;
    db.drop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn stored_rows_are_merged_once_under_concurrency() {
    let Some(db) = TestDatabase::create().await else { return };
    let dir = TempDir::new().unwrap();
    let now = now_ms();
    let server = Running::start(&db.url, dir.path(), |_| {}).await;
    let old = r#"{"items":[{"type":"T","name":"n","count":100,"min":1,"max":7,"sum":20}]}"#;
    for round in 0..20 {
        let domain = format!("app-{round}");
        server.app.db.save_reports(&domain, hour_of(now), &[("transaction", old.into())]).await.unwrap();
        server.send(&frames(&domain, 0, 1, now).1).await;
        server.wait_for((round + 1, 0, 0)).await;
        let query = || {
            let (reports, domain) = (server.app.reports.clone(), domain.clone());
            tokio::spawn(async move { reports.query(ReportKind::Transaction, &domain, hour_of(now)).await.unwrap() })
        };
        let queries: Vec<_> = (0..20).map(|_| query()).collect();
        assert_eq!(server.app.reports.flush().await, FlushStats { written: 1, failed: 0 });
        for query in queries {
            assert_eq!(count_of(&query.await.unwrap(), "n"), 101);
        }
        assert_eq!(count_of(&stored(&db, &domain, hour_of(now)).await, "n"), 101);
    }
    server.stop().await;
    db.drop().await;
}

/// 在 `addr` 上转发到真实的 MySQL，用来模拟数据库恢复。
async fn proxy(addr: SocketAddr, target: String) {
    let listener = TcpListener::bind(addr).await.unwrap();
    loop {
        let (mut client, _) = listener.accept().await.unwrap();
        let target = target.clone();
        tokio::spawn(async move {
            let mut server = TcpStream::connect(target).await.unwrap();
            let _ = tokio::io::copy_bidirectional(&mut client, &mut server).await;
        });
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn reports_survive_a_database_outage() {
    let Some(db) = TestDatabase::create().await else { return };
    let dir = TempDir::new().unwrap();
    let seed = db.open();
    seed.ensure_schema().await.unwrap();
    sqlx::query("INSERT INTO cat_config(name,content) VALUES('runtime','{\"longTransactionMs\":3}')").execute(&seed.pool).await.unwrap();
    let proxy_addr = TcpListener::bind("127.0.0.1:0").await.unwrap().local_addr().unwrap();
    let (credentials, rest) = db.url.strip_prefix("mysql://").unwrap().split_once('@').unwrap();
    let (target, name) = rest.split_once('/').unwrap();
    let started = Instant::now();
    let server = Running::start(&format!("mysql://{credentials}@{proxy_addr}/{name}"), dir.path(), |s| s.flush_interval = Duration::from_millis(200)).await;
    assert!(started.elapsed() < Duration::from_secs(7), "{:?}", started.elapsed());

    let now = now_ms();
    server.send(&frames("app", 0, 100, now).1).await;
    server.wait_for((100, 0, 0)).await;
    assert_eq!(count_of(&server.app.reports.query(ReportKind::Transaction, "app", hour_of(now)).await.unwrap(), "n"), 100);
    assert_eq!(server.app.reports.domains(hour_of(now)).await, ["app"]);
    assert!(server.app.reports.query(ReportKind::Transaction, "other", hour_of(now)).await.is_err());
    assert_eq!(server.app.runtime().long_transaction_ms, 1000);

    let proxy = tokio::spawn(proxy(proxy_addr, target.to_owned()));
    let recovered = timeout(Duration::from_secs(20), async {
        while seed.load_report("transaction", "app", hour_of(now)).await.unwrap().is_none() {
            sleep(Duration::from_millis(100)).await;
        }
    });
    assert!(recovered.await.is_ok());
    assert_eq!(count_of(&stored(&db, "app", hour_of(now)).await, "n"), 100);
    assert_eq!(server.app.runtime().long_transaction_ms, 3);
    server.stop().await;
    proxy.abort();
    db.drop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn shutdown_is_bounded_when_the_database_is_down() {
    let dir = TempDir::new().unwrap();
    let server = Running::start("mysql://cat:cat@127.0.0.1:1/cat", dir.path(), |_| {}).await;
    let (ids, frames) = frames("app", 0, 10, now_ms());
    server.send(&frames).await;
    server.wait_for((10, 0, 0)).await;
    let elapsed = server.stop().await;
    assert!(elapsed < Duration::from_secs(8), "{elapsed:?}");
    assert!(logview::find(dir.path(), &ids[9]).unwrap().is_some());
}

#[tokio::test(flavor = "multi_thread")]
async fn messages_outside_the_time_range_are_lost() {
    let Some(db) = TestDatabase::create().await else { return };
    let dir = TempDir::new().unwrap();
    let server = Running::start(&db.url, dir.path(), |_| {}).await;
    let old = now_ms() - 72 * HOUR_MS;
    server.send(&frames("app", 0, 1, old).1).await;
    server.wait_for((0, 0, 1)).await;
    assert!(server.app.reports.domains(hour_of(old)).await.is_empty());
    assert_eq!(server.app.reports.flush().await, FlushStats::default());
    server.stop().await;
    db.drop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn only_changed_hours_are_written() {
    let Some(db) = TestDatabase::create().await else { return };
    let dir = TempDir::new().unwrap();
    let server = Running::start(&db.url, dir.path(), |_| {}).await;
    let now = now_ms();
    let long_domain = "长".repeat(200);
    for domain in ["Shop", "shop", " shop ", "", &long_domain] {
        server.send(&frames(domain, 0, 1, now).1).await;
    }
    server.wait_for((5, 0, 0)).await;
    assert_eq!(server.app.reports.flush().await, FlushStats { written: 4, failed: 0 });
    assert_eq!(server.app.reports.flush().await, FlushStats::default());
    let expected = HashSet::from(["Shop".to_owned(), "shop".into(), "unknown".into(), "长".repeat(128)]);
    assert_eq!(db.open().domains(hour_of(now)).await.unwrap().into_iter().collect::<HashSet<_>>(), expected);
    assert_eq!(count_of(&stored(&db, "shop", hour_of(now)).await, "n"), 2);
    server.send(&frames("Shop", 1, 1, now).1).await;
    server.wait_for((6, 0, 0)).await;
    assert_eq!(server.app.reports.flush().await, FlushStats { written: 1, failed: 0 });
    server.stop().await;
    db.drop().await;
}
