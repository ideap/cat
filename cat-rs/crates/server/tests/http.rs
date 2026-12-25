//! HTTP 接口测试。需要数据库的用例在没有 `CAT_TEST_DATABASE_URL` 时跳过。
mod common;

use std::net::SocketAddr;
use std::time::{Duration, Instant};

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{HeaderMap, Request, StatusCode};
use cat_server::app::AppState;
use cat_server::config::Settings;
use cat_server::http::{router, routes};
use cat_server::report::model::ReportKind;
use cat_server::time::{hour_of, now_ms, period_text};
use common::{Running, SAMPLES, TestDatabase, accept_samples, frames, sample};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::time::sleep;
use tower::ServiceExt;

const PERIOD: &str = "period=2026-12-25T10:00:00";

/// 没有启动端口和数据库的服务，用默认端口号，这样能核对客户端路由的完整内容。
fn offline(vars: &[(&str, &str)]) -> AppState {
    let vars = [&[("HOME", "/nonexistent"), ("CAT_DATABASE_URL", "mysql://cat:cat@127.0.0.1:1/cat")], vars].concat();
    let settings = Settings::from_lookup(|name| vars.iter().rev().find(|(n, _)| *n == name).map(|(_, v)| (*v).to_owned())).unwrap();
    AppState::new(settings).unwrap().0
}

async fn call(router: &Router, method: &str, uri: &str, body: Option<&str>) -> (StatusCode, HeaderMap, String) {
    let mut request = Request::builder().method(method).uri(uri);
    if body.is_some() {
        request = request.header("content-type", "application/json");
    }
    let response = router.clone().oneshot(request.body(body.map_or_else(Body::empty, |b| b.to_owned().into())).unwrap()).await.unwrap();
    let (parts, body) = response.into_parts();
    (parts.status, parts.headers, String::from_utf8(to_bytes(body, usize::MAX).await.unwrap().to_vec()).unwrap())
}

async fn call_json(router: &Router, method: &str, uri: &str, body: Option<&str>) -> (u16, Value) {
    let (status, _, body) = call(router, method, uri, body).await;
    (status.as_u16(), serde_json::from_str(&body).unwrap_or_else(|e| panic!("{uri}: {e}: {body}")))
}

async fn data(router: &Router, uri: &str) -> Value {
    let (status, mut body) = call_json(router, "GET", uri, None).await;
    assert_eq!((status, &body["code"], &body["message"]), (200, &json!(0), &json!("ok")), "{uri}");
    body["data"].take()
}

fn item<'a>(report: &'a Value, kind: &str, name: &str) -> &'a Value {
    report["items"].as_array().unwrap().iter().find(|i| i["type"] == kind && i["name"] == name).unwrap_or_else(|| panic!("{kind}/{name} not in {report}"))
}

async fn raw(addr: SocketAddr, request: &[u8]) -> String {
    let mut stream = TcpStream::connect(addr).await.unwrap();
    stream.write_all(request).await.unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).await.unwrap();
    response
}

#[tokio::test]
async fn client_router_matches_the_documented_bytes() {
    let router = router(offline(&[])).unwrap();
    let (status, headers, body) = call(&router, "GET", "/cat/s/router?op=json&domain=a&ip=b&hostname=c", None).await;
    assert_eq!((status, headers["content-type"].to_str().unwrap()), (StatusCode::OK, "text/plain;charset=UTF-8"));
    assert_eq!(body, r#"{"kvs":{"routers":"127.0.0.1:2280;","sample":"1.0","block":"false","startTransactionTypes":"Cache.;Squirrel.","matchTransactionTypes":"SQL"}}"#);
    let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<property-config>
   <property id="routers" value="127.0.0.1:2280;"/>
   <property id="sample" value="1.0"/>
   <property id="block" value="false"/>
   <property id="startTransactionTypes" value="Cache.;Squirrel."/>
   <property id="matchTransactionTypes" value="SQL"/>
</property-config>
"#;
    for uri in ["/cat/s/router?op=xml", "/cat/s/router", "/cat/s/router?domain=%ff&domain=x"] {
        let (status, headers, body) = call(&router, "GET", uri, None).await;
        assert_eq!((status, headers["content-type"].to_str().unwrap(), body.as_str()), (StatusCode::OK, "text/plain;charset=UTF-8", xml), "{uri}");
    }
    let (_, headers, body) = call(&router, "GET", "/cat/s/launch", None).await;
    assert_eq!(headers["content-type"], "application/xml;charset=UTF-8");
    let launch = r#"<?xml version="1.0" encoding="utf-8"?>
<config mode="client">
   <servers>
      <server ip="127.0.0.1" port="2280" http-port="8080"/>
   </servers>
</config>
"#;
    assert_eq!(body, launch);
}

#[tokio::test]
async fn every_error_uses_the_common_body() {
    let router = router(offline(&[])).unwrap();
    let big = format!(r#"{{"sample":1,"x":"{}"}}"#, "a".repeat(65 * 1024));
    for (method, uri, body, status) in [
        ("GET", "/api/reports/transaction", None, 400),
        ("GET", "/api/reports/transaction?domain=a&period=yesterday", None, 400),
        ("GET", "/api/overview?period=2026-12-25", None, 400),
        ("GET", "/api/logview", None, 400),
        ("GET", "/api/nope", None, 404),
        ("GET", "/nope", None, 404),
        ("GET", "/assets/nope.js", None, 404),
        ("POST", "/nope", None, 404),
        ("GET", "/api/../../etc/passwd", None, 404),
        ("GET", "/%2e%2e/%2e%2e/etc/passwd", None, 404),
        ("POST", "/api/config", Some("{}"), 405),
        ("POST", "/config", None, 405),
        ("DELETE", "/health/live", None, 405),
        ("PUT", "/api/config", None, 415),
        ("PUT", "/api/config", Some("{"), 400),
        ("PUT", "/api/config", Some("[1]"), 400),
        ("PUT", "/api/config", Some(&big), 413),
    ] {
        let (actual, body) = call_json(&router, method, uri, body).await;
        assert_eq!((actual, body["code"].as_u64()), (status, Some(u64::from(status))), "{method} {uri} {body}");
        assert!(body["message"].as_str().is_some_and(|m| !m.is_empty()) && body.get("data").is_none(), "{method} {uri} {body}");
    }
    assert_eq!(call_json(&router, "GET", "/api/nope", None).await.1["message"], "Not Found");
    assert_eq!(call_json(&router, "POST", "/api/config", None).await.1["message"], "Method Not Allowed");
    assert_eq!(call_json(&router, "GET", "/api/logview?messageId=nope", None).await, (200, json!({"code": 1, "message": "Logview not found: nope"})));
}

#[tokio::test]
async fn every_route_has_an_enforced_permission() {
    let is_word = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_lowercase());
    for route in routes() {
        let parts: Vec<_> = route.permission.split(':').collect();
        assert!(parts.len() == 3 && parts.iter().all(|p| is_word(p)), "{}", route.permission);
        let router = router(offline(&[("CAT_DENIED_PERMISSIONS", route.permission)])).unwrap();
        for other in routes() {
            // 路由和健康检查之外的接口要访问数据库，这里只关心是否被权限拦下。
            if other.permission == route.permission {
                let (status, body) = call_json(&router, other.method.as_str(), other.path, None).await;
                assert_eq!((status, body), (403, json!({"code": 403, "message": format!("没有权限: {}", route.permission)})), "{}", other.path);
            }
        }
    }
    let read_only = router(offline(&[("CAT_DENIED_PERMISSIONS", "config:runtime:update")])).unwrap();
    assert_eq!(data(&read_only, "/api/config").await["sample"], json!(1.0));
    let error = router(offline(&[("CAT_DENIED_PERMISSIONS", "config:runtime:updat")])).unwrap_err().to_string();
    assert!(error.contains("CAT_DENIED_PERMISSIONS") && error.contains("config:runtime:updat"), "{error}");
}

#[tokio::test]
async fn console_pages_and_headers() {
    let web = TempDir::new().unwrap();
    std::fs::create_dir(web.path().join("assets")).unwrap();
    std::fs::write(web.path().join("index.html"), "<html>").unwrap();
    std::fs::write(web.path().join("assets/a.js"), "js").unwrap();
    let router = router(offline(&[("CAT_WEB_DIR", web.path().to_str().unwrap())])).unwrap();
    for page in ["/", "/transaction?domain=a", "/event", "/problem", "/heartbeat", "/logview?messageId=x", "/config"] {
        let (status, headers, body) = call(&router, "GET", page, None).await;
        assert_eq!((status, headers["content-type"].to_str().unwrap(), body.as_str()), (StatusCode::OK, "text/html", "<html>"), "{page}");
        assert_eq!((&headers["x-content-type-options"], &headers["x-frame-options"]), (&"nosniff".parse().unwrap(), &"DENY".parse().unwrap()));
        assert!(headers.get("cache-control").is_none());
    }
    assert_eq!(call(&router, "GET", "/assets/a.js", None).await.2, "js");
    for uri in ["/api/config", "/api/nope"] {
        let (_, headers, _) = call(&router, "GET", uri, None).await;
        assert_eq!(headers["cache-control"], "no-store");
        assert_eq!(headers["x-frame-options"], "DENY");
        assert!(headers.get("access-control-allow-origin").is_none());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn python_client_request_is_accepted() {
    let Some(db) = TestDatabase::create().await else { return };
    let dir = TempDir::new().unwrap();
    let server = Running::start(&db.url, dir.path(), |_| {}).await;
    let request = "Get http://127.0.0.1:8080/cat/s/router?op=json&domain=py-bin&ip=172.30.0.2&hostname=cursor HTTP/1.0\r\nHost 127.0.0.1\r\nConnection: close\r\n\r\n";
    let started = Instant::now();
    let response = raw(server.http, request.as_bytes()).await;
    assert!(started.elapsed() < Duration::from_millis(900), "连接没有及时关闭");
    let (head, body) = response.split_once("\r\n\r\n").unwrap();
    let head = head.to_lowercase();
    assert!(head.starts_with("http/1.0 200") || head.starts_with("http/1.1 200"), "{head}");
    assert!(head.contains(&format!("content-length: {}", body.len())) && !head.contains("transfer-encoding"), "{head}");
    assert!(response.len() < 2047);
    let kvs = serde_json::from_str::<Value>(body).unwrap()["kvs"].take();
    assert!(kvs.as_object().unwrap().len() == 5 && kvs.as_object().unwrap().values().all(Value::is_string), "{kvs}");
    // 保持连接的正常请求也能用，停机不会被空闲连接拖住。
    let mut idle = TcpStream::connect(server.http).await.unwrap();
    idle.write_all(b"GET /health/live HTTP/1.1\r\nHost: x\r\n\r\n").await.unwrap();
    assert!(idle.read(&mut [0; 1024]).await.unwrap() > 0);
    let elapsed = server.stop().await;
    assert!(elapsed < Duration::from_secs(2), "{elapsed:?}");
    db.drop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn reports_and_logviews_match_the_samples() {
    let Some(db) = TestDatabase::create().await else { return };
    let dir = TempDir::new().unwrap();
    let server = Running::start(&db.url, dir.path(), accept_samples).await;
    server.send(&SAMPLES.map(sample)).await;
    server.wait_for((11, 0, 0)).await;
    let router = router(server.app.clone()).unwrap();

    let overview = data(&router, &format!("/api/overview?{PERIOD}")).await;
    let domains = ["java-demo", "java-s01", "py-bin", "py-sample01", "py-text"];
    assert_eq!(overview, json!({"period": "2026-12-25T10:00", "domains": domains, "received": 11, "lost": 0, "logviewDropped": 0}));
    let utc_hour = data(&router, "/api/overview?period=2026-12-25T02:00").await;
    assert_eq!(utc_hour["domains"], json!(["py-text-utc"]));

    let transactions = data(&router, &format!("/api/reports/transaction?domain=java-demo&{PERIOD}")).await;
    assert_eq!((&transactions["domain"], &transactions["period"], &transactions["ips"]), (&json!("java-demo"), &json!("2026-12-25T10:00"), &json!(["172.30.0.2"])));
    assert_eq!(
        *item(&transactions, "SQL", "root.q0"),
        json!({"type": "SQL", "name": "root.q0", "count": 1, "failCount": 1, "failPercent": 100.0, "min": 0, "max": 0, "avg": 0.01, "sum": 0,
            "sampleMessageId": "java-demo-ac1e0002-499490-2", "line95": 1, "line99": 1})
    );
    let events = data(&router, &format!("/api/reports/event?domain=java-demo&{PERIOD}")).await;
    let batch = item(&events, "Biz", "standalone");
    assert_eq!((&batch["count"], &batch["failCount"], &batch["sampleMessageId"]), (&json!(57), &json!(3), &json!("")));
    let problems = data(&router, "/api/reports/problem?domain=java-demo&period=2026-12-25T10:59").await;
    assert_eq!(
        problems["items"],
        json!([
            {"status": "Biz", "type": "Biz", "name": "standalone", "count": 3, "messageIds": []},
            {"status": "failure", "type": "SQL", "name": "root.q0", "count": 1, "messageIds": ["java-demo-ac1e0002-499490-2"]},
        ])
    );
    let business = data(&router, &format!("/api/reports/business?domain=py-bin&{PERIOD}")).await;
    assert_eq!(
        business,
        json!({"domain": "py-bin", "period": "2026-12-25T10:00", "ips": ["172.30.0.2"], "items": [
            {"name": "m.count", "tags": "", "kind": "count", "count": 10, "sum": 0.0, "avg": 0.0},
            {"name": "m.dur", "tags": "", "kind": "duration", "count": 1, "sum": 152.0, "avg": 152.0},
        ]})
    );
    let empty = json!({"domain": "nope", "period": "2026-12-25T10:00", "items": [], "ips": []});
    for kind in ReportKind::ALL {
        assert_eq!(data(&router, &format!("/api/reports/{}?domain=nope&{PERIOD}", kind.as_str())).await, empty);
    }
    let now = data(&router, "/api/reports/heartbeat?domain=nope&period=").await["period"].as_str().unwrap().to_owned();
    let hour = hour_of(now_ms());
    assert!([hour, hour - 1].iter().any(|h| period_text(*h, chrono_tz::Asia::Shanghai) == now), "{now}");

    // PT1 样本没有时区，按服务时区解释后，Logview 时间应与该解释一致。
    for (id, name, kind, micros, timestamp) in [
        ("py-bin-ac1e0002.5479-499490-2", "T1", "transaction", 12_000, 1_798_164_160_594_i64),
        ("py-text-ac1e0002.5483-499490-10003", "T1", "transaction", 12_000, 1_798_164_166_180),
        ("py-text-utc-ac1e0002.5488-499490-20008", "ok", "event", 0, 1_798_135_371_780),
    ] {
        let uri = format!("/api/logview?messageId={id}");
        while call_json(&router, "GET", &uri, None).await.1["code"] != 0 {
            sleep(Duration::from_millis(50)).await;
        }
        let view = data(&router, &uri).await;
        assert_eq!((&view["messageId"], &view["hostName"], &view["rootMessageId"]), (&json!(id), &json!("cursor"), &json!("")));
        let root = &view["message"];
        assert_eq!((&root["name"], &root["kind"], &root["durationMicros"], &root["timestamp"]), (&json!(name), &json!(kind), &json!(micros), &json!(timestamp)));
    }
    let tabbed = data(&router, "/api/logview?messageId=py-text-ac1e0002.5483-499490-10006").await;
    assert_eq!(tabbed["message"]["data"], "a\tb\nc");
    server.stop().await;
    db.drop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn deepest_tree_can_be_viewed() {
    let Some(db) = TestDatabase::create().await else { return };
    let dir = TempDir::new().unwrap();
    let server = Running::start(&db.url, dir.path(), |_| {}).await;
    let id = format!("app-0a000001-{}-1", hour_of(now_ms()));
    let mut payload = [b"NT1".as_slice(), b"\x03app", &[0; 5], &[id.len() as u8], id.as_bytes(), &[0; 3]].concat();
    payload.extend(b"t\0\x01T\x01n".repeat(cat_protocol::MAX_DEPTH));
    payload.extend(b"T\x010\0\0".repeat(cat_protocol::MAX_DEPTH));
    server.send(&[[&(payload.len() as u32).to_be_bytes(), payload.as_slice()].concat()]).await;
    server.wait_for((1, 0, 0)).await;
    let router = router(server.app.clone()).unwrap();
    let mut body = String::new();
    while !body.starts_with(r#"{"code":0"#) {
        sleep(Duration::from_millis(50)).await;
        body = call(&router, "GET", &format!("/api/logview?messageId={id}"), None).await.2;
    }
    assert_eq!(body.matches(r#""kind":"transaction""#).count(), cat_protocol::MAX_DEPTH);
    server.stop().await;
    db.drop().await;
}

async fn sample_in_router(router: &Router) -> Value {
    let body = call(router, "GET", "/cat/s/router?op=json", None).await.2;
    serde_json::from_str::<Value>(&body).unwrap()["kvs"]["sample"].take()
}

#[tokio::test(flavor = "multi_thread")]
async fn config_updates_are_validated_and_persisted() {
    let Some(db) = TestDatabase::create().await else { return };
    let dir = TempDir::new().unwrap();
    let server = Running::start(&db.url, dir.path(), |_| {}).await;
    let router = router(server.app.clone()).unwrap();
    let mut expected =
        json!({"tcpPort": 0, "httpPort": 0, "advertiseIp": "127.0.0.1", "logviewDir": dir.path(), "logviewKeepHours": 24, "sample": 1.0, "longTransactionMs": 1000});
    assert_eq!(data(&router, "/api/config").await, expected);

    for bad in [r#"{"sample":0,"longTransactionMs":5}"#, r#"{"sample":1e-20}"#, r#"{"advertiseIp":"cat.example.com;evil"}"#, r#"{"logviewKeepHours":""}"#] {
        assert_eq!(call_json(&router, "PUT", "/api/config", Some(bad)).await.0, 400, "{bad}");
    }
    let (_, body) = call_json(&router, "PUT", "/api/config", Some(r#"{"sample":0}"#)).await;
    assert!(body["message"].as_str().unwrap().contains("0.000001 到 1"), "{body}");
    assert_eq!(sample_in_router(&router).await, "1.0");
    assert_eq!(data(&router, "/api/config").await, expected);

    let form = r#"{"advertiseIp":"10.0.0.5","sample":0.5,"logviewKeepHours":48,"longTransactionMs":800,"tcpPort":1,"httpPort":2,"logviewDir":"/x"}"#;
    for (field, value) in [("advertiseIp", json!("10.0.0.5")), ("sample", json!(0.5)), ("logviewKeepHours", json!(48)), ("longTransactionMs", json!(800))] {
        expected[field] = value;
    }
    assert_eq!(call_json(&router, "PUT", "/api/config", Some(form)).await, (200, json!({"code": 0, "message": "ok", "data": expected})));
    assert_eq!(sample_in_router(&router).await, "0.5");
    server.stop().await;

    let server = Running::start(&db.url, dir.path(), |_| {}).await;
    assert_eq!(data(&cat_server::http::router(server.app.clone()).unwrap(), "/api/config").await, expected);
    server.stop().await;
    db.drop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn clients_keep_working_without_a_database() {
    let dir = TempDir::new().unwrap();
    let server = Running::start("mysql://cat:cat@127.0.0.1:1/cat", dir.path(), |_| {}).await;
    server.send(&frames("app", 0, 3, now_ms()).1).await;
    server.wait_for((3, 0, 0)).await;
    let router = router(server.app.clone()).unwrap();
    assert_eq!(sample_in_router(&router).await, "1.0");
    assert_eq!(data(&router, "/api/overview").await["domains"], json!(["app"]));
    assert_eq!(item(&data(&router, "/api/reports/transaction?domain=app").await, "T", "n")["count"], 3);
    assert_eq!(data(&router, "/health/live").await, "up");
    for (method, uri, body) in [("GET", "/health/ready", None), ("GET", "/api/reports/transaction?domain=other", None), ("PUT", "/api/config", Some(r#"{"sample":0.5}"#))]
    {
        assert_eq!(call_json(&router, method, uri, body).await, (503, json!({"code": 503, "message": "数据库暂时不可用"})), "{uri}");
    }
    assert_eq!(sample_in_router(&router).await, "1.0");
    server.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn ready_when_the_database_answers() {
    let Some(db) = TestDatabase::create().await else { return };
    let app = offline(&[("CAT_DATABASE_URL", &db.url)]);
    assert_eq!(data(&router(app).unwrap(), "/health/ready").await, "up");
    db.drop().await;
}
