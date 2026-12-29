//! 告警、运营配置、历史重建、业务指标上报接口和登录。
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
}

pub async fn state(State(app): State<AppState>) -> ApiResult<Value> {
    success(crate::cluster::view(&app))
}

pub async fn alerts(State(app): State<AppState>, query: Result<Query<AlertQuery>, QueryRejection>) -> ApiResult<Vec<AlertRecord>> {
    let Query(q) = query?;
    let (_, from, to) = range(&app, q.period.as_deref(), Some(q.report_type.as_deref().unwrap_or("day")))?;
    let (a, b) = crate::alert::bounds(&app, from, to);
    success(crate::alert::records(&app.db, a, b, q.domain.as_deref().unwrap_or_default()).await.map_err(db)?)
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
    AlertConfig { rules: vec![], channels: vec![channel.clone()] }.validate().map_err(ApiError::bad_request)?;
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
    if span == Span::Hour || to > crate::time::hour_of(now_ms()) {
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

pub async fn session(State(app): State<AppState>, headers: HeaderMap) -> ApiResult<Value> {
    let enabled = app.settings.admin.is_some();
    let user = (enabled && auth::allowed(&app.settings, headers.get(COOKIE).and_then(|v| v.to_str().ok()))).then(|| app.settings.admin.as_ref().map(|a| a.0.clone()));
    success(json!({ "enabled": enabled, "user": user.flatten() }))
}

fn with_cookie(cookie: String) -> Response {
    ([(SET_COOKIE, cookie)], success("ok")).into_response()
}

pub async fn login(State(app): State<AppState>, body: Result<Json<Login>, JsonRejection>) -> Result<Response, ApiError> {
    let Json(l) = body?;
    let Some(token) = auth::issue(&app.settings, &l.user, &l.password) else {
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        return Err(ApiError::Http(StatusCode::UNAUTHORIZED, "用户名或密码错误".into()));
    };
    Ok(with_cookie(format!("{}={token}; Path=/; HttpOnly; SameSite=Strict; Max-Age={}", auth::COOKIE, auth::TTL_SECONDS)))
}

pub async fn logout() -> Response {
    with_cookie(format!("{}=; Path=/; HttpOnly; SameSite=Strict; Max-Age=0", auth::COOKIE))
}
