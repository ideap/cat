//! 告警、运营配置、历史重建、业务指标上报接口和登录。
use std::collections::BTreeMap;

use axum::Json;
use axum::extract::rejection::{JsonRejection, QueryRejection};
use axum::extract::{Query, State};
use axum::http::header::{COOKIE, SET_COOKIE};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use cat_protocol::{Kind, Message, MessageTree};
use serde::Deserialize;
use serde_json::{Value, json};

use super::report::range;
use super::response::{ApiError, ApiResult, success};
use crate::alert::{AlertConfig, AlertRecord, Channel};
use crate::app::AppState;
use crate::auth;
use crate::ops::Ops;
use crate::report::history::Span;
use crate::time::now_ms;

fn db(error: anyhow::Error) -> ApiError {
    ApiError::database(&error)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AlertQuery {
    period: Option<String>,
    report_type: Option<String>,
    domain: Option<String>,
    /// 逗号分隔的来源。
    source: Option<String>,
    level: Option<String>,
}

pub async fn state(State(app): State<AppState>) -> ApiResult<Value> {
    success(crate::cluster::view(&app))
}

pub async fn alerts(State(app): State<AppState>, query: Result<Query<AlertQuery>, QueryRejection>) -> ApiResult<Vec<AlertRecord>> {
    let Query(q) = query?;
    let (_, from, to) = range(&app, q.period.as_deref(), Some(q.report_type.as_deref().unwrap_or("day")))?;
    let (a, b) = crate::alert::bounds(&app, from, to);
    let mut list = crate::alert::records(&app.db, a, b, q.domain.as_deref().unwrap_or_default()).await.map_err(db)?;
    let keep = |f: &Option<String>, v: &str| f.as_deref().is_none_or(|f| f.is_empty() || f.split(',').any(|x| x == v));
    list.retain(|r| keep(&q.source, &r.source) && keep(&q.level, &r.level));
    success(list)
}

/// 外部写入一条告警记录，对应原版 `/cat/r/alert?op=insert`。
pub async fn insert_alert(State(app): State<AppState>, body: Result<Json<AlertRecord>, JsonRejection>) -> ApiResult<&'static str> {
    let Json(mut r) = body?;
    if r.domain.trim().is_empty() || r.content.trim().is_empty() || !matches!(r.level.as_str(), "warning" | "error") {
        return Err(ApiError::bad_request("需要 domain、content，level 为 warning 或 error"));
    }
    let at = if r.alert_time.is_empty() {
        crate::alert::local(&app, now_ms())
    } else {
        chrono::NaiveDateTime::parse_from_str(&r.alert_time, "%Y-%m-%dT%H:%M:%S").map_err(|_| ApiError::bad_request("alertTime 格式为 yyyy-MM-ddTHH:mm:ss"))?
    };
    let cut = |s: &str, n: usize, d: &str| if s.is_empty() { d.to_owned() } else { s.chars().take(n).collect() };
    (r.rule_name, r.source) = (cut(&r.rule_name, 120, "外部告警"), cut(&r.source, 32, "external"));
    (r.domain, r.content, r.delivery) = (cut(&r.domain, 128, ""), cut(&r.content, 1000, ""), String::new());
    crate::alert::save(&app.db, &r, at).await.map_err(db)?;
    success("ok")
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Outbound {
    channel: String,
    title: String,
    content: String,
    domain: String,
    receivers: Vec<String>,
}

/// 通过已配置的通道发送通知，对应原版 `/cat/r/alert?op=alert`。
pub async fn send_alert(State(app): State<AppState>, body: Result<Json<Outbound>, JsonRejection>) -> ApiResult<&'static str> {
    let Json(o) = body?;
    if o.receivers.is_empty() || o.content.is_empty() {
        return Err(ApiError::bad_request("需要 receivers 和 content"));
    }
    let r = AlertRecord {
        rule_name: o.title,
        source: "external".into(),
        level: "warning".into(),
        domain: o.domain,
        alert_time: crate::alert::local(&app, now_ms()).format("%Y-%m-%dT%H:%M:%S").to_string(),
        content: o.content,
        ..Default::default()
    };
    crate::alert::send_to(&app, &o.channel, &r, o.receivers).await.map_err(|e| ApiError::bad_request(format!("发送失败: {e}")))?;
    success("ok")
}

pub async fn access(State(app): State<AppState>) -> ApiResult<Value> {
    if app.settings.admin.is_none() {
        return success(json!({ "enabled": false }));
    }
    let access = app.access();
    let codes: std::collections::BTreeSet<_> = super::routes().into_iter().map(|r| r.permission).collect();
    let effective: BTreeMap<_, _> = codes.into_iter().map(|c| (c, access.required(c))).collect();
    let local: Vec<_> = access.users.iter().filter(|u| !u.hash.is_empty()).map(|u| u.name.clone()).collect();
    success(json!({ "enabled": true, "ldap": app.settings.ldap.is_some(), "access": access.public(), "effective": effective, "localUsers": local }))
}

pub async fn save_access(State(app): State<AppState>, headers: HeaderMap, body: Result<Json<auth::Access>, JsonRejection>) -> ApiResult<&'static str> {
    let Json(next) = body?;
    let admin = app.settings.admin.as_ref().map(|a| a.0.clone()).ok_or_else(|| ApiError::bad_request("未启用登录，请先设置 CAT_ADMIN_PASSWORD"))?;
    let old = app.access();
    let mine = current(&app, &headers).map_or(0, |(_, r)| r);
    // 不能授予或改动比自己高的级别。
    if old.users.iter().chain(&next.users).any(|u| u.role > mine) {
        return Err(ApiError::Http(StatusCode::FORBIDDEN, "存在比当前用户级别更高的用户，需要更高权限".into()));
    }
    let codes: Vec<&str> = super::routes().into_iter().map(|r| r.permission).collect();
    if mine < auth::SUPER && ["auth:access:query", "auth:access:update"].iter().any(|c| old.required(c) != next.required(c)) {
        return Err(ApiError::Http(StatusCode::FORBIDDEN, "只有内置管理员能修改用户管理接口的级别".into()));
    }
    let prepared = tokio::task::spawn_blocking(move || next.prepared(&old, &admin, |p| codes.iter().any(|c| auth::covers(p, c))))
        .await
        .map_err(|e| db(e.into()))?
        .map_err(ApiError::bad_request)?;
    app.save_access(prepared).await.map_err(db)?;
    success("ok")
}

/// 进程、线程和运行时状况，对应原版首页的 threadDump。
pub async fn system(State(app): State<AppState>) -> ApiResult<Value> {
    let read = |p: &str| std::fs::read_to_string(p).unwrap_or_default();
    let field = |text: &str, key: &str| text.lines().find_map(|l| l.strip_prefix(key)).map(|v| v.trim_start_matches(':').trim().to_owned()).unwrap_or_default();
    let status = read("/proc/self/status");
    let mut threads: Vec<Value> = std::fs::read_dir("/proc/self/task")
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| {
            let dir = e.path();
            let of = |f: &str| std::fs::read_to_string(dir.join(f)).unwrap_or_default();
            let st = of("status");
            json!({ "id": e.file_name().to_string_lossy(), "name": field(&st, "Name"), "state": field(&st, "State"), "wait": of("wchan"),
                "switches": field(&st, "voluntary_ctxt_switches") })
        })
        .collect();
    threads.sort_by_key(|t| t["id"].as_str().and_then(|i| i.parse::<u64>().ok()));
    let rt = tokio::runtime::Handle::current().metrics();
    success(json!({ "version": env!("CARGO_PKG_VERSION"), "pid": std::process::id(), "memory": field(&status, "VmRSS"), "peakMemory": field(&status, "VmHWM"),
        "openFiles": std::fs::read_dir("/proc/self/fd").map_or(0, Iterator::count), "workers": rt.num_workers(), "tasks": rt.num_alive_tasks(),
        "queued": rt.global_queue_depth(), "liveHours": app.reports.live_len(), "roles": app.settings.roles, "smtp": app.settings.smtp.is_some(),
        "startedMs": app.with_stats(|s| s.started_ms), "threads": threads }))
}

/// 立即把内存中的报表写库。
pub async fn checkpoint(State(app): State<AppState>) -> ApiResult<Value> {
    let s = app.flush().await.map_err(db)?;
    success(json!({ "written": s.written, "failed": s.failed }))
}

#[derive(Deserialize)]
pub struct LiveQuery {
    kinds: String,
    domain: String,
    hour: i64,
}

pub async fn live(State(app): State<AppState>, query: Result<Query<LiveQuery>, QueryRejection>) -> Result<Json<crate::report::service::LiveReply>, ApiError> {
    let Query(q) = query?;
    let kinds: Vec<_> = q.kinds.split(',').filter_map(crate::report::model::ReportKind::parse).collect();
    Ok(Json(app.reports.live(&kinds, &q.domain, q.hour).await.map_err(db)?))
}

pub async fn peer_send(State(app): State<AppState>, body: Result<Json<crate::alert::Outgoing>, JsonRejection>) -> ApiResult<&'static str> {
    let Json(o) = body?;
    crate::alert::send_here(&app, &o).await.map_err(ApiError::bad_request)?;
    success("ok")
}

pub async fn alert_config(State(app): State<AppState>) -> ApiResult<AlertConfig> {
    success((*app.alerts()).clone())
}

pub async fn save_alert_config(State(app): State<AppState>, body: Result<Json<AlertConfig>, JsonRejection>) -> ApiResult<AlertConfig> {
    let Json(config) = body?;
    config.validate().map_err(ApiError::bad_request)?;
    app.save_alerts(config.clone()).await.map_err(db)?;
    success(config)
}

pub async fn test_channel(State(app): State<AppState>, body: Result<Json<Channel>, JsonRejection>) -> ApiResult<&'static str> {
    let Json(channel) = body?;
    AlertConfig { channels: vec![channel.clone()], ..Default::default() }.validate().map_err(ApiError::bad_request)?;
    let record = AlertRecord {
        rule_name: "测试".into(),
        source: "test".into(),
        level: "warning".into(),
        domain: "cat".into(),
        alert_time: String::new(),
        alert_value: 0.0,
        content: "这是一条 CAT 测试告警".into(),
        delivery: String::new(),
    };
    crate::alert::deliver(&app, &channel, &record).await.map_err(|e| ApiError::bad_request(format!("发送失败: {e}")))?;
    success("ok")
}

pub async fn ops(State(app): State<AppState>) -> ApiResult<Ops> {
    success((*app.ops()).clone())
}

pub async fn save_ops(State(app): State<AppState>, body: Result<Json<Ops>, JsonRejection>) -> ApiResult<Ops> {
    let Json(ops) = body?;
    ops.validate().map_err(ApiError::bad_request)?;
    app.save_ops(ops.clone()).await.map_err(db)?;
    success(ops)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Reload {
    period: String,
    report_type: String,
    #[serde(default)]
    domain: String,
}

/// 重新生成一个已结束周期的历史报表。
pub async fn reload(State(app): State<AppState>, body: Result<Json<Reload>, JsonRejection>) -> ApiResult<Value> {
    let Json(r) = body?;
    let (span, from, to) = range(&app, Some(&r.period), Some(&r.report_type))?;
    if matches!(span, Span::Hour | Span::Custom) || to > crate::time::hour_of(now_ms()) {
        return Err(ApiError::bad_request("只能重建已经结束的天、周、月报表"));
    }
    let only = Some(r.domain.as_str()).filter(|d| !d.is_empty());
    let mut built = 0;
    if span != Span::Day {
        let mut day = from;
        while day < to {
            let next = Span::Day.bounds(day, app.settings.timezone).1;
            built += app.reports.build_history(Span::Day, day, next, only, true).await.map_err(db)?;
            day = next;
        }
    }
    built += app.reports.build_history(span, from, to, only, true).await.map_err(db)?;
    success(json!({ "built": built }))
}

#[derive(Deserialize)]
pub struct MetricUpload {
    domain: String,
    metrics: Vec<MetricPoint>,
}

#[derive(Deserialize)]
struct MetricPoint {
    key: String,
    /// count / duration / latest
    #[serde(rename = "type", default)]
    kind: String,
    #[serde(default)]
    count: u64,
    #[serde(default)]
    sum: i64,
    #[serde(default)]
    tags: String,
    timestamp: Option<i64>,
}

/// 通过 HTTP 批量上报业务指标，对应原版 `/cat/r/monitor`。
pub async fn upload_metrics(State(app): State<AppState>, body: Result<Json<MetricUpload>, JsonRejection>) -> ApiResult<Value> {
    let Json(body) = body?;
    if body.domain.trim().is_empty() || body.metrics.len() > 1000 {
        return Err(ApiError::bad_request("需要 domain，且一次最多 1000 条"));
    }
    if !app.has_role("consumer") {
        return Err(ApiError::Http(StatusCode::SERVICE_UNAVAILABLE, "本节点不接收数据".into()));
    }
    let now = now_ms();
    let mut trees = Vec::new();
    for m in &body.metrics {
        let (status, data) = match (m.kind.as_str(), m.tags.is_empty()) {
            ("" | "count", true) => ("C", m.count.to_string()),
            ("" | "count", false) => ("TC", format!("{},{},{}", m.count, m.count, m.tags)),
            ("duration", true) => ("S,C", format!("{},{}", m.count.max(1), m.sum)),
            ("duration", false) => ("TD", format!("{},{},{}", m.count.max(1), m.sum, m.tags)),
            ("latest", true) => ("L", m.count.to_string()),
            _ => return Err(ApiError::bad_request(format!("指标 {} 的 type 不支持（latest 不能带标签）", m.key))),
        };
        let message = Message {
            kind: Kind::Metric,
            depth: 0,
            timestamp_ms: m.timestamp.unwrap_or(now),
            mtype: "".into(),
            name: m.key.as_str().into(),
            status: status.into(),
            data: data.into(),
            duration_us: 0,
        };
        let tree = MessageTree { domain: body.domain.as_str().into(), messages: vec![message], ..Default::default() };
        let hour = crate::ingest::report_hour(&tree, now, app.settings.late_hours).ok_or_else(|| ApiError::bad_request(format!("指标 {} 的时间超出允许范围", m.key)))?;
        trees.push((hour, tree));
    }
    for (hour, tree) in &trees {
        app.reports.apply(*hour, tree, app.runtime().long_transaction_ms);
    }
    success(json!({ "accepted": trees.len() }))
}

#[derive(Deserialize)]
pub struct Login {
    user: String,
    password: String,
}

fn current(app: &AppState, headers: &HeaderMap) -> Option<(String, u32)> {
    auth::session(&app.settings, &app.access(), headers.get(COOKIE).and_then(|v| v.to_str().ok()))
}

pub async fn session(State(app): State<AppState>, headers: HeaderMap) -> ApiResult<Value> {
    let enabled = app.settings.admin.is_some();
    let me = current(&app, &headers);
    let role = me.as_ref().map(|m| m.1);
    let access = app.access();
    let mut denied: Vec<&str> = super::routes()
        .into_iter()
        .map(|r| r.permission)
        .filter(|p| app.settings.denied_permissions.contains(*p) || (enabled && access.required(p) > role.unwrap_or(0)))
        .collect();
    denied.sort_unstable();
    denied.dedup();
    success(json!({ "enabled": enabled, "user": me.map(|m| m.0), "role": role, "denied": denied }))
}

fn with_cookie(cookie: String) -> Response {
    ([(SET_COOKIE, cookie)], success("ok")).into_response()
}

pub async fn login(State(app): State<AppState>, body: Result<Json<Login>, JsonRejection>) -> Result<Response, ApiError> {
    let Json(l) = body?;
    let Some(token) = auth::issue(&app.settings, &app.access(), &l.user, &l.password).await else {
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        return Err(ApiError::Http(StatusCode::UNAUTHORIZED, "用户名或密码错误".into()));
    };
    Ok(with_cookie(format!("{}={token}; Path=/; HttpOnly; SameSite=Strict; Max-Age={}", auth::COOKIE, auth::TTL_SECONDS)))
}

pub async fn logout() -> Response {
    with_cookie(format!("{}=; Path=/; HttpOnly; SameSite=Strict; Max-Age=0", auth::COOKIE))
}
