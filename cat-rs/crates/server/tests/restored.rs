//! 补回功能的集成测试：历史报表、调用链、派生报表、告警、集群和登录。
mod common;

use std::time::Duration;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::Request;
use cat_server::http::router;
use cat_server::report::history::Span;
use cat_server::time::{hour_of, now_ms, period_text};
use chrono_tz::Asia::Shanghai;
use common::{Running, TestDatabase, count_of, frames};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::sync::mpsc;
use tokio::time::sleep;
use tower::ServiceExt;

async fn call(r: &Router, method: &str, uri: &str, body: Option<Value>, cookie: &str) -> (u16, String, Value) {
    let request = Request::builder().method(method).uri(uri).header("content-type", "application/json").header("cookie", cookie);
    let response = r.clone().oneshot(request.body(body.map_or_else(Body::empty, |b| b.to_string().into())).unwrap()).await.unwrap();
    let (parts, body) = response.into_parts();
    let text = String::from_utf8(to_bytes(body, usize::MAX).await.unwrap().to_vec()).unwrap();
    let set = parts.headers.get("set-cookie").map(|v| v.to_str().unwrap().split(';').next().unwrap().to_owned()).unwrap_or_default();
    (parts.status.as_u16(), set, serde_json::from_str(&text).unwrap_or(Value::String(text)))
}

async fn get(r: &Router, uri: &str) -> Value {
    let (status, _, mut body) = call(r, "GET", uri, None, "").await;
    assert_eq!((status, &body["code"]), (200, &json!(0)), "{uri}: {body}");
    body["data"].take()
}

async fn send(r: &Router, method: &str, uri: &str, body: Value) -> (u16, Value) {
    let (status, _, body) = call(r, method, uri, Some(body), "").await;
    (status, body)
}

async fn eventually(r: &Router, uri: &str, done: impl Fn(&Value) -> bool) -> Value {
    for _ in 0..100 {
        let (_, _, body) = call(r, "GET", uri, None, "").await;
        if done(&body) {
            return body;
        }
        sleep(Duration::from_millis(100)).await;
    }
    panic!("{uri} 等待超时");
}

fn pt1(domain: &str, ip: &str, id: &str, parent: &str, ms: i64, lines: &[&str]) -> Vec<u8> {
    let at = chrono::DateTime::from_timestamp_millis(ms).unwrap().with_timezone(&Shanghai).format("%Y-%m-%d %H:%M:%S.000");
    let mut body = format!("PT1\t{domain}\thost\t{ip}\tmain\t1\tmain\t{id}\t{parent}\t{parent}\tnull\n");
    for line in lines {
        body += &format!("{}{at}\t{}\t\n", &line[..1], &line[2..]);
    }
    [&(body.len() as u32).to_be_bytes(), body.as_bytes()].concat()
}

#[tokio::test(flavor = "multi_thread")]
async fn history_merges_hours_and_is_materialized() {
    let Some(db) = TestDatabase::create().await else { return };
    let dir = TempDir::new().unwrap();
    let server = Running::start(&db.url, dir.path(), |s| s.late_hours = 24 * 90).await;
    let (day, next) = Span::Day.bounds(hour_of(now_ms()) - 24 * 40, Shanghai);
    server.send(&[frames("app", 0, 3, day * 3_600_000).1, frames("app", 0, 2, (day + 5) * 3_600_000).1].concat()).await;
    server.wait_for((5, 0, 0)).await;
    server.app.reports.flush().await;
    let r = router(server.app.clone()).unwrap();
    let period = period_text(day + 7, Shanghai);
    for span in ["day", "week", "month"] {
        assert_eq!(count_of(&get(&r, &format!("/api/reports/transaction?domain=app&period={period}&reportType={span}")).await, "n"), 5, "{span}");
    }
    let trend = get(&r, &format!("/api/trend?report=transaction&domain=app&period={period}&reportType=day&type=T&name=n")).await;
    assert_eq!(trend["buckets"].as_array().unwrap().len(), 24);
    assert_eq!(trend["trend"]["points"][period_text(day, Shanghai)][0], 3.0);

    let (status, body) = send(&r, "POST", "/api/history/rebuild", json!({"period": period, "reportType": "day"})).await;
    assert_eq!((status, &body["data"]["built"]), (200, &json!(1)));
    assert_eq!(send(&r, "POST", "/api/history/rebuild", json!({"period": period_text(hour_of(now_ms()), Shanghai), "reportType": "day"})).await.0, 400);
    // 小时数据清掉后仍能读到已合并的历史报表。
    server.app.db.purge_reports(next).await.unwrap();
    server.stop().await;
    let server = Running::start(&db.url, dir.path(), |_| {}).await;
    let r = router(server.app.clone()).unwrap();
    assert_eq!(count_of(&get(&r, &format!("/api/reports/transaction?domain=app&period={period}&reportType=month")).await, "n"), 5);
    assert_eq!(get(&r, &format!("/api/overview?period={period}&reportType=day")).await["domains"], json!(["app"]));
    assert_eq!(call(&r, "GET", "/api/reports/event?domain=app&reportType=year", None, "").await.0, 400);
    server.stop().await;
    db.drop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn call_chain_reports_and_trace() {
    let Some(db) = TestDatabase::create().await else { return };
    let dir = TempDir::new().unwrap();
    let server = Running::start(&db.url, dir.path(), |_| {}).await;
    let now = now_ms();
    let h = hour_of(now);
    let period = format!("period={}", period_text(h, Shanghai));
    let (root, child) = (format!("web-0a000001-{h}-1"), format!("user-0a000001-{h}-2"));
    let heartbeat = r#"H|Heartbeat|127.0.0.1|0|<status><runtime><java-classpath>cat-client-3.1.0.jar</java-classpath></runtime><os system-load-average="2.0"/></status>"#;
    let lines = [
        "t|URL|/home",
        "t|Call|getUser",
        "E|Call.app|user|0|",
        "E|Call.server|10.0.0.2|0|",
        &format!("E|RemoteCall||0|{child}"),
        "T|Call|getUser|ERR|20000us|",
        "A|SQL|selectUser|0|10000us|select 1",
        "E|Cache.redis|order:Hit|0|",
        "E|Exception|Boom|ERR|boom",
        "T|URL|/home|0|50000us|",
    ]
    .map(|l| l.replace('|', "\t"));
    let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
    server
        .send(&[
            pt1("web", "10.0.0.1", &root, "null", now, &lines),
            pt1("user", "10.0.0.2", &child, &root, now, &["A\tService\tgetUser\t0\t15000us\t"]),
            pt1("web", "10.0.0.1", &format!("web-0a000001-{h}-3"), "null", now, &[&heartbeat.replace('|', "\t")]),
        ])
        .await;
    server.wait_for((3, 0, 0)).await;
    server.app.reports.flush().await;
    let r = router(server.app.clone()).unwrap();

    assert_eq!(get(&r, &format!("/api/reports/cross?domain=web&{period}")).await["items"][0]["target"], "user");
    assert_eq!(get(&r, &format!("/api/reports/cross?domain=user&{period}")).await["items"][0]["target"], "web");
    let deps = get(&r, &format!("/api/dependency?domain=user&{period}")).await;
    assert_eq!((&deps["items"][0]["direction"], &deps["items"][0]["health"]), (&json!("in"), &json!("error")));
    assert_eq!(get(&r, &format!("/api/topology?{period}")).await["edges"].as_array().unwrap().len(), 2);
    assert_eq!(get(&r, &format!("/api/storage?{period}&type=SQL")).await["items"][0]["name"], "select");
    assert_eq!(get(&r, &format!("/api/cache?domain=web&{period}")).await["hits"][0]["hit"], 1);
    assert_eq!(get(&r, &format!("/api/top?{period}")).await["items"][0]["errors"], 1);
    for kind in ["service", "client", "heavy", "utilization", "jar"] {
        let stats = get(&r, &format!("/api/statistics?{period}&type={kind}")).await;
        assert!(!stats["items"].as_array().unwrap().is_empty(), "{kind}");
    }
    assert!(!get(&r, &format!("/api/overload?{period}")).await["items"].as_array().unwrap().is_empty());
    assert_eq!(count_of(&get(&r, &format!("/api/reports/transaction?domain=web&{period}&ip=10.0.0.1")).await, "getUser"), 1);
    assert_eq!(count_of(&get(&r, &format!("/api/reports/transaction?domain=web&{period}&grouped=true")).await, "All"), 1);
    assert_eq!(get(&r, &format!("/api/trend?report=heartbeat&domain=web&{period}")).await["series"][0]["name"], "System.LoadAverage");

    eventually(&r, &format!("/api/logview?messageId={child}"), |b| b["code"] == 0).await;
    let trace = get(&r, &format!("/api/trace?messageId={child}")).await;
    assert_eq!((&trace["rootMessageId"], &trace["services"]), (&json!(root), &json!(2)));
    assert_eq!((&trace["spans"][0]["selfMicros"], &trace["spans"][2]["remote"]), (&json!(20000), &json!(true)));
    assert_eq!(get(&r, "/api/state").await["nodes"][0]["stats"]["received"], 3);
    server.stop().await;
    db.drop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn alerts_fire_once_and_reach_the_webhook() {
    let Some(db) = TestDatabase::create().await else { return };
    let dir = TempDir::new().unwrap();
    let server = Running::start(&db.url, dir.path(), |_| {}).await;
    let (tx, mut rx) = mpsc::unbounded_channel::<Value>();
    let hook = Router::new().route(
        "/hook",
        axum::routing::post(move |axum::Json(v): axum::Json<Value>| async move {
            tx.send(v).unwrap();
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/hook", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, hook).await.unwrap() });

    let r = router(server.app.clone()).unwrap();
    let now = now_ms();
    let upload = json!({"domain": "app", "metrics": [{"key": "orders", "count": 12, "timestamp": now - 60_000}]});
    assert_eq!(send(&r, "POST", "/api/metrics", upload).await.0, 200);
    assert_eq!(send(&r, "PUT", "/api/alerts/config", json!({"rules": [{"name": "x", "source": "bad"}]})).await.0, 400);
    let config = json!({"rules": [{"name": "busy", "source": "business", "domain": "app", "target": "orders", "threshold": 10, "level": "error"}],
        "channels": [{"name": "hook", "url": url, "format": "json", "receiver": "ops"}]});
    assert_eq!(send(&r, "PUT", "/api/alerts/config", config.clone()).await.0, 200);
    assert_eq!(send(&r, "POST", "/api/alerts/test", config["channels"][0].clone()).await.0, 200);
    assert_eq!(rx.recv().await.unwrap()["type"], "test");

    assert_eq!(cat_server::alert::check(&server.app, now).await.unwrap(), 1);
    let sent = rx.recv().await.unwrap();
    assert_eq!((&sent["value"], &sent["receiver"], &sent["level"]), (&json!(12.0), &json!("ops"), &json!("error")));
    assert_eq!(cat_server::alert::check(&server.app, now).await.unwrap(), 0);
    let period = period_text(hour_of(now), Shanghai);
    assert_eq!(get(&r, &format!("/api/alerts?period={period}")).await[0]["delivery"], "hook: ok");
    assert_eq!(get(&r, &format!("/api/statistics?type=alert&period={period}")).await["items"][0]["error"], 1);
    server.stop().await;
    db.drop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn cluster_shares_reports_routes_and_logviews() {
    let Some(db) = TestDatabase::create().await else { return };
    let (d1, d2) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let a = Running::start(&db.url, d1.path(), |s| s.node_id = "a".into()).await;
    let b = Running::start(&db.url, d2.path(), |s| s.node_id = "b".into()).await;
    let now = now_ms();
    let (ids, first) = frames("app", 0, 3, now);
    a.send(&first).await;
    b.send(&frames("app", 10, 4, now).1).await;
    a.wait_for((3, 0, 0)).await;
    b.wait_for((4, 0, 0)).await;
    a.app.reports.flush().await;
    b.app.reports.flush().await;
    let (ra, rb) = (router(a.app.clone()).unwrap(), router(b.app.clone()).unwrap());
    let uri = format!("/api/reports/transaction?domain=app&period={}", period_text(hour_of(now), Shanghai));
    assert_eq!(count_of(&get(&ra, &uri).await, "n"), 7);

    let ops = json!({"projects": [{"domain": "app", "sample": 0.5, "nodes": ["b"]}], "blockedDomains": ["blocked"]});
    assert_eq!(send(&ra, "PUT", "/api/ops", ops).await.0, 200);
    cat_server::cluster::beat(&a.app).await.unwrap();
    cat_server::cluster::beat(&b.app).await.unwrap();
    let kvs = get_routes(&ra).await;
    assert_eq!(kvs, json!(format!("127.0.0.1:{};127.0.0.1:{};", b.addr.port(), a.addr.port())));
    assert_eq!(get(&rb, "/api/ops").await["projects"][0]["sample"], 0.5);
    assert_eq!(get(&rb, "/api/state").await["nodes"][0]["leader"], true);
    eventually(&rb, &format!("/api/logview?messageId={}", ids[0]), |body| body["code"] == 0).await;

    b.send(&[frames("blocked", 0, 1, now).1, frames("app", 50, 1, now).1].concat()).await;
    b.wait_for((5, 0, 0)).await;
    assert_eq!(get(&rb, "/api/state").await["nodes"][1]["stats"]["blocked"], 1);

    // 一个节点重启后不会重复累加。
    a.stop().await;
    let a = Running::start(&db.url, d1.path(), |s| s.node_id = "a".into()).await;
    a.send(&frames("app", 90, 1, now).1).await;
    a.wait_for((1, 0, 0)).await;
    assert_eq!(count_of(&get(&router(a.app.clone()).unwrap(), &uri).await, "n"), 9); // b 上刚收到、尚未落库的一条也计入。
    a.stop().await;
    b.stop().await;
    db.drop().await;
}

async fn get_routes(r: &Router) -> Value {
    call(r, "GET", "/cat/s/router?op=json&domain=app", None, "").await.2["kvs"]["routers"].take()
}

#[tokio::test(flavor = "multi_thread")]
async fn login_protects_changes_when_enabled() {
    let Some(db) = TestDatabase::create().await else { return };
    let dir = TempDir::new().unwrap();
    let server = Running::start(&db.url, dir.path(), |s| s.admin = Some(("admin".into(), "test-only-pass".into()))).await;
    let r = router(server.app.clone()).unwrap();
    assert_eq!(send(&r, "PUT", "/api/config", json!({"sample": 0.5})).await.0, 401);
    assert_eq!(call(&r, "GET", "/api/alerts/config", None, "cat_session=9999999999.00").await.0, 401);
    get(&r, "/api/config").await;
    assert_eq!(send(&r, "POST", "/api/login", json!({"user": "admin", "password": "wrong"})).await.0, 401);
    let (status, cookie, _) = call(&r, "POST", "/api/login", Some(json!({"user": "admin", "password": "test-only-pass"})), "").await;
    assert_eq!(status, 200);
    assert_eq!(call(&r, "PUT", "/api/config", Some(json!({"sample": 0.5})), &cookie).await.0, 200);
    assert_eq!(call(&r, "GET", "/api/session", None, &cookie).await.2["data"]["user"], "admin");
    server.stop().await;
    db.drop().await;
}

fn quiet(s: &mut cat_server::config::Settings) {
    s.late_hours = 24 * 10;
    s.alert_interval = Duration::from_secs(3600);
}

fn one(domain: &str, ip: &str, n: usize, ms: i64, lines: &[&str]) -> Vec<u8> {
    let heartbeats = lines.iter().any(|l| l.starts_with('H'));
    let wrapped: Vec<&str> = if heartbeats { lines.to_vec() } else { ["t|Job|run"].into_iter().chain(lines.iter().copied()).chain(["T|Job|run|0|1000us|"]).collect() };
    let lines: Vec<String> = wrapped.iter().map(|l| l.replace('|', "\t")).collect();
    pt1(domain, ip, &format!("{domain}-0a000001-{}-{n}", hour_of(ms)), "null", ms, &lines.iter().map(String::as_str).collect::<Vec<_>>())
}

#[tokio::test(flavor = "multi_thread")]
async fn report_details_ranges_and_limits() {
    let Some(db) = TestDatabase::create().await else { return };
    let dir = TempDir::new().unwrap();
    let server = Running::start(&db.url, dir.path(), quiet).await;
    let r = router(server.app.clone()).unwrap();
    let ops = json!({"filters": [{"domain": "app", "type": "Noise"}], "tpTypes": {"default": ["URL"]}, "longThresholds": {"app": {"long-sql": 200}},
        "domainLimits": {"small": {"maxNames": 1}}, "ignoredDomains": ["small"], "allReport": [{"report": "transaction", "type": "URL"}],
        "storageGroups": [{"id": "default", "type": "SQL", "group": "g1", "title": "主库"}],
        "topology": {"rules": [{"type": "SQL", "warningMs": 100, "errorMs": 10000}]}});
    assert_eq!(send(&r, "PUT", "/api/ops", ops).await.0, 200);

    let (day, _) = Span::Day.bounds(hour_of(now_ms()) - 24 * 3, Shanghai);
    let at = day * 3_600_000 + 5 * 60_000;
    let mut batch = Vec::new();
    for i in 0..50 {
        let ip = format!("10.1.0.{i}");
        let status = if i == 0 { "500" } else { "0" };
        batch.push(one("app", &ip, i, at, &[&format!("A|URL|/home|{status}|{}000us|", 1000 + i), "A|SQL|selectX|0|600000us|", "A|Noise|x|0|1000us|"]));
    }
    // 只有慢调用、没有失败的小时也要保存。
    batch.push(one("app", "10.1.0.1", 100, at + 3_600_000, &["A|URL|/home|0|3000000us|"]));
    let beat = |v: u32| format!(r#"H|Heartbeat|127.0.0.1|0|<status><os system-load-average="{v}.0"/></status>"#);
    batch.push(one("app", "10.1.0.1", 101, at, &[&beat(2)]));
    batch.push(one("app", "10.1.0.1", 102, at + 60_000, &[&beat(4)]));
    batch.push(one("small", "10.9.0.1", 103, at, &["A|URL|/a|0|1000us|", "A|URL|/b|0|1000us|"]));
    server.send(&batch).await;
    server.wait_for((54, 0, 0)).await;
    server.app.reports.flush().await;
    server.stop().await;
    let server = Running::start(&db.url, dir.path(), quiet).await;
    let r = router(server.app.clone()).unwrap();
    let p = format!("domain=app&period={}", period_text(day, Shanghai));

    let report = get(&r, &format!("/api/reports/transaction?{p}&grouped=true")).await;
    assert_eq!((count_of(&report, "All"), report["items"].as_array().unwrap().len()), (50, 3));
    let d = get(&r, &format!("/api/detail?report=transaction&type=URL&name=/home&{p}")).await;
    assert_eq!(
        (d["machines"].as_array().unwrap().len(), &d["codes"][0]["code"], d["distribution"].as_object().unwrap().values().map(|v| v.as_u64().unwrap()).sum::<u64>()),
        (50, &json!("500"), 50)
    );
    assert!(d["failMessageId"].as_str().unwrap().ends_with("-0") && d["longestMessageId"].as_str().unwrap().ends_with("-49"));
    assert!(d["tp"]["5"]["line95"].as_u64().unwrap() >= 1000, "{d}");
    let minute = get(&r, &format!("/api/trend?report=transaction&type=URL&name=/home&ip=10.1.0.49&{p}")).await;
    assert_eq!(minute["trend"]["points"]["5"][0], 1.0);

    let issues = get(&r, &format!("/api/problems?{p}&type=long-sql&threshold=500")).await;
    assert_eq!((&issues["tiers"]["long-sql"][0], &issues["items"][0]["count"], &issues["threads"][0]["name"]), (&json!(200), &json!(50), &json!("main")));
    assert_eq!(issues["minutes"]["5"]["count"], 50);
    assert_eq!(get(&r, &format!("/api/problems?{p}&thread=other")).await["items"], json!([]));
    assert_eq!(get(&r, &format!("/api/problems?{p}&type=heartbeat")).await["machines"][0]["count"], 2);

    let range = format!("domain=app&reportType=custom&period={}&end={}", period_text(day, Shanghai), period_text(day + 2, Shanghai));
    assert_eq!(count_of(&get(&r, &format!("/api/reports/transaction?{range}")).await, "/home"), 51);
    assert_eq!(get(&r, &format!("/api/problems?{range}&type=long-url&threshold=3000")).await["items"][0]["count"], 1);
    let long = format!("domain=app&ip=10.1.0.1&reportType=custom&period={}&end={}", period_text(day - 1, Shanghai), period_text(day + 72, Shanghai));
    let trend = get(&r, &format!("/api/trend?report=transaction&type=URL&name=/home&{long}")).await;
    let sum: f64 = trend["trend"]["points"].as_object().unwrap().values().map(|v| v[0].as_f64().unwrap()).sum();
    assert_eq!(sum, 2.0);
    assert_eq!(call(&r, "GET", &format!("/api/overview?reportType=custom&period={0}&end={0}", period_text(day, Shanghai)), None, "").await.0, 400);

    let period = period_text(day, Shanghai);
    assert_eq!(send(&r, "POST", "/api/history/rebuild", json!({"period": period, "reportType": "day"})).await.0, 200);
    let spans = [("day", period_text(day, Shanghai)), ("week", period.clone())];
    for (span, start) in spans {
        let hb = get(&r, &format!("/api/trend?report=heartbeat&{p}&reportType={span}&type=10.1.0.1")).await;
        assert_eq!(hb["series"][0]["points"][start][2], 3.0, "{hb}");
    }

    let small = get(&r, &format!("/api/reports/transaction?domain=small&period={period}")).await;
    assert_eq!(count_of(&small, "OTHERS"), 1);
    assert_eq!(get(&r, &format!("/api/statistics?type=all&period={period}")).await["items"][0]["count"], 50);
    assert_eq!(get(&r, &format!("/api/statistics?type=all&keyword=URL&period={period}")).await["items"][0]["name"], "app");
    let storage = get(&r, &format!("/api/storage?type=SQL&keyword=g1&period={period}")).await;
    assert_eq!(storage["summary"][0]["title"], "主库", "{storage}");
    assert_eq!(get(&r, &format!("/api/dependency?{p}")).await["items"][0]["health"], "warning");
    let health = get(&r, &format!("/api/health?{p}&minutes=60")).await;
    assert_eq!(health["metrics"]["url"][5]["count"], 50.0);

    assert_eq!(send(&r, "POST", "/api/system/checkpoint", json!({})).await.0, 200);
    assert!(get(&r, "/api/system").await["workers"].as_u64().unwrap() > 0);
    server.stop().await;
    db.drop().await;
}

/// 最小的 SMTP 服务，把收到的信交给测试。
async fn smtp() -> (u16, mpsc::UnboundedReceiver<String>) {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (tx, rx) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            let (read, mut write) = socket.into_split();
            let mut lines = BufReader::new(read).lines();
            write.write_all(b"220 test\r\n").await.unwrap();
            let (mut mail, mut data) = (String::new(), false);
            while let Ok(Some(line)) = lines.next_line().await {
                let reply: &[u8] = if data && line == "." {
                    data = false;
                    tx.send(std::mem::take(&mut mail)).unwrap();
                    b"250 ok\r\n"
                } else if data {
                    mail += &(line + "\n");
                    continue;
                } else if line.starts_with("DATA") {
                    data = true;
                    b"354 go\r\n"
                } else if line.starts_with("RCPT") {
                    mail += &(line + "\n");
                    b"250 ok\r\n"
                } else if line.starts_with("QUIT") {
                    let _ = write.write_all(b"221 bye\r\n").await;
                    break;
                } else {
                    b"250 ok\r\n"
                };
                write.write_all(reply).await.unwrap();
            }
        }
    });
    (port, rx)
}

#[tokio::test(flavor = "multi_thread")]
async fn alerts_route_mail_and_recover() {
    let Some(db) = TestDatabase::create().await else { return };
    let dir = TempDir::new().unwrap();
    let (port, mut mails) = smtp().await;
    let server = Running::start(&db.url, dir.path(), |s| {
        quiet(s);
        s.smtp = Some(cat_server::config::Smtp { host: "127.0.0.1".into(), port, tls: "none".into(), from: "cat@example.com".into(), login: None });
    })
    .await;
    let (tx, mut rx) = mpsc::unbounded_channel::<String>();
    let hook = Router::new().route(
        "/sms",
        axum::routing::get(move |q: axum::extract::RawQuery| async move {
            tx.send(q.0.unwrap_or_default()).unwrap();
            "SUCCESS"
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/sms", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, hook).await.unwrap() });
    let r = router(server.app.clone()).unwrap();

    let ops = json!({"business": [{"domain": "app", "id": "rate", "title": "转化率", "expression": "${#app#,#paid#,#count#} / ${#app#,#all#,#count#} * 100"}],
        "dashboards": {"board": [{"domain": "app", "id": "rate"}, {"domain": "app", "id": "paid"}]}});
    assert_eq!(send(&r, "PUT", "/api/ops", ops).await.0, 200);
    let h = hour_of(now_ms());
    let at = now_ms() / 60_000 * 60_000 - 60_000;
    let upload = json!({"domain": "app", "metrics": [{"key": "paid", "count": 30, "timestamp": at}, {"key": "all", "count": 40, "timestamp": at}]});
    assert_eq!(send(&r, "POST", "/api/metrics", upload).await.0, 200);
    let period = period_text(hour_of(at), Shanghai);
    let board = get(&r, &format!("/api/business?domain=app&dashboard=board&period={period}")).await;
    assert_eq!((&board["series"][0]["title"], &board["series"][0]["total"]), (&json!("转化率"), &json!(75.0)));
    assert_eq!(get(&r, &format!("/api/business?domain=app&period={period}&reportType=day")).await["series"][0]["total"], 75.0);

    server.send(&[one("app", "10.0.0.1", 1, at, &["E|Exception|Boom|E|x", "E|Exception|Noise|E|x", "E|Exception|Noise|E|x", "A|SQL|selectX|E|1000us|"])]).await;
    server.wait_for((1, 0, 0)).await;
    let (from, to) = ("00:00", "24:00");
    let now_local = chrono::DateTime::from_timestamp_millis(at + 60_000).unwrap().with_timezone(&Shanghai);
    let other = (now_local + chrono::Duration::hours(2)).format("%H:00").to_string();
    let other_end = (now_local + chrono::Duration::hours(3)).format("%H:00").to_string();
    let config = json!({
        "rules": [
            {"name": "rate", "source": "business", "domain": "app", "target": "rate", "threshold": 50, "start": from, "end": to, "group": "g", "priority": 2,
             "and": [{"condition": "expr", "expression": "last < 100"}], "or": [{"level": "error", "all": [{"condition": "max", "threshold": 70}]}]},
            {"name": "low", "source": "business", "domain": "app", "target": "paid", "group": "g", "priority": 1},
            {"name": "off", "source": "business", "domain": "app", "target": "paid", "start": other, "end": other_end},
            {"name": "db", "source": "storage", "domain": "app", "type": "SQL", "target": "*;*;select", "metric": "fail", "channels": ["sms"]},
            {"name": "self", "source": "system", "target": "node", "condition": "sum", "minutes": 10, "threshold": 0, "channels": ["sms"]}
        ],
        "channels": [{"name": "mail", "format": "smtp"},
            {"name": "sms", "url": url, "format": "custom", "method": "GET", "contact": "phone", "template": "to=${receiver}", "successCode": "SUCCESS", "batch": false}],
        "policies": [{"source": "*", "domain": "app", "channels": ["mail"], "recoverMinutes": 1}],
        "receivers": [{"source": "*", "email": "ops@example.com", "phone": "100"}, {"source": "business", "domain": "app", "email": "dev@example.com"},
            {"source": "storage", "domain": "app", "phone": "200"}, {"source": "*", "domain": "else", "email": "no@example.com"}],
        "exceptions": [{"domain": "default", "name": "Total", "warning": 1, "error": 2}],
        "excludes": [{"domain": "default", "name": "Noise"}]
    });
    assert_eq!(send(&r, "PUT", "/api/alerts/config", config).await.0, 200);
    assert_eq!(cat_server::alert::check(&server.app, at + 60_000).await.unwrap(), 3);
    let (a, b) = (mails.recv().await.unwrap(), mails.recv().await.unwrap());
    let both = a + &b;
    assert!(both.contains("ops@example.com") && both.contains("dev@example.com") && !both.contains("no@example.com"), "{both}");
    assert_eq!((rx.recv().await.unwrap(), rx.recv().await.unwrap()), ("to=100".to_owned(), "to=200".to_owned()));
    assert_eq!(get(&r, &format!("/api/alerts?period={period}&level=error&source=business")).await[0]["ruleName"], "rate");
    assert_eq!(get(&r, &format!("/api/alerts?period={period}&source=exception")).await[0]["level"], "warning");

    // 接收流量记在收到的那一分钟，下一次检查会触发自身告警，同时业务告警恢复。
    cat_server::alert::check(&server.app, now_ms() + 120_000).await.unwrap();
    let window = format!("reportType=custom&period={period}&end={}", period_text(h + 2, Shanghai));
    assert_eq!(get(&r, &format!("/api/alerts?{window}&source=system")).await[0]["domain"], "cat");
    assert_eq!(get(&r, &format!("/api/alerts?{window}&level=recovered")).await.as_array().unwrap().len(), 3);
    let history = get(&r, "/api/state/history").await;
    if hour_of(now_ms()) == h {
        assert_eq!((&history["nodes"][0]["received"], &history["domains"][0]["domain"]), (&json!(1.0), &json!("app")), "{history}");
        assert_eq!(get(&r, "/api/state/history?reportType=day").await["nodes"][0]["received"], 1.0);
    }

    assert_eq!(send(&r, "POST", "/api/alerts", json!({"domain": "app", "level": "error", "content": "外部"})).await.0, 200);
    assert_eq!(send(&r, "POST", "/api/alerts/send", json!({"channel": "mail", "title": "t", "content": "c", "receivers": ["x@example.com"]})).await.0, 200);
    while !mails.recv().await.unwrap().contains("x@example.com") {}
    let summary = get(&r, &format!("/api/alerts/summary?domain=app&{window}")).await;
    assert_eq!(summary["related"]["errors"].as_array().unwrap().len(), 1);
    server.stop().await;
    db.drop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn cluster_roles_and_live_merge() {
    let Some(db) = TestDatabase::create().await else { return };
    let (d1, d2) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let admin = Some(("admin".to_owned(), "test-only-pass".to_owned()));
    let roles = |r: &[&str]| r.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
    let a = Running::start(&db.url, d1.path(), |s| (s.node_id, s.roles, s.admin) = ("a".into(), roles(&["job", "alarm"]), admin.clone())).await;
    let b = Running::start(&db.url, d2.path(), |s| (s.node_id, s.roles, s.admin) = ("b".into(), roles(&["consumer", "send"]), admin.clone())).await;
    for n in [&a, &b, &a] {
        cat_server::cluster::beat(&n.app).await.unwrap();
    }
    assert!(cat_server::cluster::leads(&a.app, "job") && !cat_server::cluster::leads(&b.app, "alarm"));
    let ra = router(a.app.clone()).unwrap();
    assert_eq!(get_routes(&ra).await, json!(format!("127.0.0.1:{};", b.addr.port())));
    assert_eq!(call(&ra, "GET", "/api/cluster/live?kinds=&domain=app&hour=1", None, "").await.0, 403);

    b.send(&frames("fresh", 0, 3, now_ms()).1).await;
    b.wait_for((3, 0, 0)).await;
    let period = period_text(hour_of(now_ms()), Shanghai);
    assert_eq!(get(&ra, &format!("/api/overview?period={period}")).await["domains"], json!(["fresh"]));
    assert_eq!(count_of(&get(&ra, &format!("/api/reports/transaction?domain=fresh&period={period}")).await, "n"), 3);

    let hook = Router::new().route("/h", axum::routing::post(|| async { "ok" }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/h", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, hook).await.unwrap() });
    let (_, cookie, _) = call(&ra, "POST", "/api/login", Some(json!({"user": "admin", "password": "test-only-pass"})), "").await;
    let (status, _, body) = call(&ra, "POST", "/api/alerts/test", Some(json!({"name": "h", "url": url})), &cookie).await;
    assert_eq!(status, 200, "{body}");
    let ops = json!({"router": {"policies": [{"networks": ["10.2."], "block": true}], "backup": "10.0.0.9:2280"}});
    assert_eq!(call(&ra, "PUT", "/api/ops", Some(ops), &cookie).await.0, 200);
    let kvs = call(&ra, "GET", "/cat/s/router?op=json&domain=app&ip=10.2.0.1", None, "").await.2["kvs"].take();
    assert_eq!(kvs["block"], "true");
    assert!(kvs["routers"].as_str().unwrap().ends_with("10.0.0.9:2280;"));
    assert_eq!(send(&ra, "POST", "/api/metrics", json!({"domain": "app", "metrics": []})).await.0, 503);
    a.stop().await;
    b.stop().await;
    db.drop().await;
}

/// 只回应绑定请求的 LDAP 服务，接受密码 ldap-pass。
async fn ldap() -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ldap://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        while let Ok((mut s, _)) = listener.accept().await {
            let mut buf = [0u8; 512];
            let n = s.read(&mut buf).await.unwrap_or(0);
            if n < 5 {
                continue;
            }
            let text = String::from_utf8_lossy(&buf[..n]);
            let code = if text.contains("uid=lee,dc=test") && text.contains("ldap-pass") { 0 } else { 49 };
            let _ = s.write_all(&[0x30, 12, 0x02, 1, buf[4], 0x61, 7, 0x0a, 1, code, 0x04, 0, 0x04, 0]).await;
        }
    });
    url
}

#[tokio::test(flavor = "multi_thread")]
async fn users_roles_and_ldap() {
    let Some(db) = TestDatabase::create().await else { return };
    let dir = TempDir::new().unwrap();
    let url = ldap().await;
    let server = Running::start(&db.url, dir.path(), |s| {
        s.admin = Some(("admin".into(), "test-only-pass".into()));
        s.ldap = Some((url, "uid={0},dc=test".into(), 1));
    })
    .await;
    let r = router(server.app.clone()).unwrap();
    let login = async |user: &str, password: &str| call(&r, "POST", "/api/login", Some(json!({"user": user, "password": password})), "").await.1;
    let admin = login("admin", "test-only-pass").await;
    let access = json!({"users": [{"name": "ann", "role": 10, "password": "ann-pass-1"}, {"name": "bob", "role": 50, "password": "bob-pass-1"}],
        "resources": {"report:top:query": 1}});
    assert_eq!(call(&r, "PUT", "/api/access", Some(access), &admin).await.0, 200);
    let stored = call(&r, "GET", "/api/access", None, &admin).await.2["data"].take();
    assert!(!stored.to_string().contains("pbkdf2") && stored["localUsers"].as_array().unwrap().len() == 2);

    assert_eq!(call(&r, "GET", "/api/top", None, "").await.0, 401);
    let ann = login("ann", "ann-pass-1").await;
    assert_eq!(call(&r, "GET", "/api/top", None, &ann).await.0, 200);
    assert_eq!(call(&r, "PUT", "/api/alerts/config", Some(json!({})), &ann).await.0, 200);
    assert_eq!(call(&r, "PUT", "/api/ops", Some(json!({})), &ann).await.0, 403);
    let session = call(&r, "GET", "/api/session", None, &ann).await.2["data"].take();
    assert_eq!(session["role"], 10);
    assert!(session["denied"].as_array().unwrap().contains(&json!("config:ops:update")));

    let lee = login("lee", "ldap-pass").await;
    assert_eq!(call(&r, "GET", "/api/top", None, &lee).await.0, 200);
    assert!(login("lee", "bad-pass").await.is_empty());

    let bob = login("bob", "bob-pass-1").await;
    let mut next = stored["access"].clone();
    next["resources"]["*:*:update"] = json!(1);
    assert_eq!(call(&r, "PUT", "/api/access", Some(next), &bob).await.0, 403);
    // 不带密码再次保存时沿用原密码；删除用户后其会话失效。
    assert_eq!(call(&r, "PUT", "/api/access", Some(stored["access"].clone()), &bob).await.0, 200);
    assert!(!login("ann", "ann-pass-1").await.is_empty());
    assert_eq!(call(&r, "PUT", "/api/access", Some(json!({"users": [{"name": "ann", "role": 1, "password": "ann-pass-2"}]})), &admin).await.0, 200);
    assert_eq!(call(&r, "GET", "/api/session", None, &ann).await.2["data"]["user"], Value::Null);
    server.stop().await;
    db.drop().await;
}
