use std::collections::HashSet;

use axum::extract::rejection::QueryRejection;
use axum::extract::{Query, State};
use axum::http::StatusCode;
use cat_protocol::{Kind, MessageTree, decode};
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;

use super::response::{ApiError, ApiResult, success};
use crate::app::AppState;
use crate::logview::{find, render};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LogviewQuery {
    message_id: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Logview {
    message_id: String,
    domain: String,
    ip: String,
    host_name: String,
    root_message_id: String,
    parent_message_id: String,
    thread_name: String,
    /// 已经是 JSON。树可以有两千多层，不能交给会递归的序列化。
    message: Box<RawValue>,
}

const MAX_TRACE_NODES: usize = 50;
const MAX_SPANS: usize = 300;

async fn local_frame(app: &AppState, id: &str) -> anyhow::Result<Option<Vec<u8>>> {
    let (dir, id) = (app.settings.logview_dir.clone(), id.to_owned());
    Ok(tokio::task::spawn_blocking(move || find(&dir, &id)).await??)
}

async fn frame(app: &AppState, id: &str) -> Result<Option<Vec<u8>>, ApiError> {
    match local_frame(app, id).await {
        Ok(Some(frame)) => Ok(Some(frame)),
        Ok(None) => Ok(crate::cluster::fetch_frame(app, id).await),
        Err(error) => {
            tracing::error!(message_id = id, "读取 Logview 失败: {error:#}");
            Err(ApiError::Http(StatusCode::INTERNAL_SERVER_ERROR, "读取 Logview 失败".into()))
        }
    }
}

fn invalid(error: impl std::fmt::Display) -> ApiError {
    tracing::error!("解析 Logview 失败: {error}");
    ApiError::Http(StatusCode::INTERNAL_SERVER_ERROR, "读取 Logview 失败".into())
}

/// 只查本节点，供其他节点取帧。没有时返回 404。
pub async fn cluster_frame(State(app): State<AppState>, query: Result<Query<LogviewQuery>, QueryRejection>) -> Result<Vec<u8>, StatusCode> {
    let Query(LogviewQuery { message_id }) = query.map_err(|_| StatusCode::BAD_REQUEST)?;
    match local_frame(&app, &message_id).await {
        Ok(Some(frame)) => Ok(frame),
        Ok(None) => Err(StatusCode::NOT_FOUND),
        Err(_) => Err(StatusCode::INTERNAL_SERVER_ERROR),
    }
}

pub async fn query(State(app): State<AppState>, query: Result<Query<LogviewQuery>, QueryRejection>) -> ApiResult<Logview> {
    let Query(LogviewQuery { message_id }) = query?;
    let frame = frame(&app, &message_id).await?.ok_or_else(|| ApiError::NotFound(format!("Logview not found: {message_id}")))?;
    let tree = decode(&frame[4..], app.settings.timezone).map_err(invalid)?;
    success(Logview {
        message: RawValue::from_string(render(&tree.messages)).map_err(invalid)?,
        message_id: tree.message_id.into_owned(),
        domain: tree.domain.into_owned(),
        ip: tree.ip.into_owned(),
        host_name: tree.host_name.into_owned(),
        root_message_id: tree.root_message_id.into_owned(),
        parent_message_id: tree.parent_message_id.into_owned(),
        thread_name: tree.thread_name.into_owned(),
    })
}

#[derive(Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Span {
    message_id: String,
    parent_message_id: String,
    domain: String,
    ip: String,
    depth: u32,
    remote: bool,
    missing: bool,
    #[serde(rename = "type")]
    kind: String,
    name: String,
    status: String,
    start: i64,
    duration_micros: u64,
    self_micros: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Trace {
    root_message_id: String,
    services: usize,
    truncated: bool,
    spans: Vec<Span>,
}

struct Cursor {
    tree: MessageTree<'static>,
    next: usize,
    offset: u32,
}

fn owned(frame: &[u8], app: &AppState) -> Option<MessageTree<'static>> {
    let t = decode(&frame[4..], app.settings.timezone).ok()?;
    let o = |s: std::borrow::Cow<'_, str>| std::borrow::Cow::<'static, str>::Owned(s.into_owned());
    Some(MessageTree {
        domain: o(t.domain),
        host_name: o(t.host_name),
        ip: o(t.ip),
        thread_group: o(t.thread_group),
        thread_id: o(t.thread_id),
        thread_name: o(t.thread_name),
        message_id: o(t.message_id),
        parent_message_id: o(t.parent_message_id),
        root_message_id: o(t.root_message_id),
        session_token: o(t.session_token),
        messages: t
            .messages
            .into_iter()
            .map(|m| cat_protocol::Message {
                kind: m.kind,
                depth: m.depth,
                timestamp_ms: m.timestamp_ms,
                mtype: o(m.mtype),
                name: o(m.name),
                status: o(m.status),
                data: o(m.data),
                duration_us: m.duration_us,
            })
            .collect(),
    })
}

/// 直接子事务耗时之和。
fn children_micros(tree: &MessageTree<'_>, index: usize) -> u64 {
    let depth = tree.messages[index].depth;
    tree.messages[index + 1..].iter().take_while(|m| m.depth > depth).filter(|m| m.depth == depth + 1 && m.kind == Kind::Transaction).map(|m| m.duration_us).sum()
}

/// 从根消息开始，沿 `RemoteCall` 事件把跨进程调用拼成一条时间线。
pub async fn trace(State(app): State<AppState>, query: Result<Query<LogviewQuery>, QueryRejection>) -> ApiResult<Trace> {
    let Query(LogviewQuery { message_id }) = query?;
    let found = frame(&app, &message_id).await?.ok_or_else(|| ApiError::NotFound(format!("Logview not found: {message_id}")))?;
    let mut start = owned(&found, &app).ok_or_else(|| invalid("decode"))?;
    if !start.root_message_id.is_empty()
        && start.root_message_id != start.message_id
        && let Some(root) = frame(&app, &start.root_message_id).await?.and_then(|f| owned(&f, &app))
    {
        start = root;
    }
    let root_message_id = start.message_id.to_string();
    let mut visited = HashSet::from([root_message_id.clone()]);
    let mut services = HashSet::new();
    let mut spans = Vec::new();
    let mut truncated = false;
    let mut stack = vec![Cursor { tree: start, next: 0, offset: 0 }];
    while let Some(cur) = stack.last_mut() {
        if spans.len() >= MAX_SPANS {
            truncated = true;
            break;
        }
        let Some(m) = cur.tree.messages.get(cur.next) else {
            stack.pop();
            continue;
        };
        let index = cur.next;
        cur.next += 1;
        if m.kind == Kind::Transaction && m.mtype != "System" || (m.kind == Kind::Transaction && index == 0) {
            services.insert(cur.tree.domain.to_string());
            spans.push(Span {
                message_id: cur.tree.message_id.to_string(),
                parent_message_id: cur.tree.parent_message_id.to_string(),
                domain: cur.tree.domain.to_string(),
                ip: cur.tree.ip.to_string(),
                depth: cur.offset + m.depth,
                remote: index == 0 && cur.offset > 0,
                kind: m.mtype.to_string(),
                name: m.name.to_string(),
                status: m.status.to_string(),
                start: m.timestamp_ms,
                duration_micros: m.duration_us,
                self_micros: m.duration_us.saturating_sub(children_micros(&cur.tree, index)),
                missing: false,
            });
        } else if m.kind == Kind::Event && m.mtype == "RemoteCall" && cat_protocol::MessageId::parse(&m.data).is_some() {
            let child = m.data.to_string();
            if visited.len() >= MAX_TRACE_NODES {
                truncated = true;
                continue;
            }
            if !visited.insert(child.clone()) {
                continue;
            }
            let depth = cur.offset + if m.name == "Next" { 0 } else { m.depth };
            let (parent, at) = (cur.tree.message_id.to_string(), m.timestamp_ms);
            match frame(&app, &child).await?.and_then(|f| owned(&f, &app)) {
                Some(tree) => {
                    // 发起调用的 span 自身耗时要扣掉被调方。
                    if m.name != "Next"
                        && let Some(root) = tree.messages.first().filter(|r| r.kind == Kind::Transaction)
                        && let Some(caller) = spans.last_mut().filter(|s| s.depth + 1 == depth)
                    {
                        caller.self_micros = caller.self_micros.saturating_sub(root.duration_us);
                    }
                    stack.push(Cursor { tree, next: 0, offset: depth })
                }
                None => {
                    let domain = cat_protocol::MessageId::parse(&child).map(|id| id.domain.to_owned()).unwrap_or_default();
                    spans.push(Span { message_id: child, parent_message_id: parent, domain, depth, remote: true, missing: true, start: at, ..Default::default() });
                }
            }
        }
    }
    success(Trace { root_message_id, services: services.len(), truncated, spans })
}
