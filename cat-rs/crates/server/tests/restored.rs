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
    assert_eq!(count_of(&get(&router(a.app.clone()).unwrap(), &uri).await, "n"), 8);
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
