use std::path::Path;

use axum::extract::rejection::QueryRejection;
use axum::extract::{Query, State};
use axum::http::StatusCode;
use cat_protocol::decode;
use chrono_tz::Tz;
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

pub async fn query(State(app): State<AppState>, query: Result<Query<LogviewQuery>, QueryRejection>) -> ApiResult<Logview> {
    let Query(LogviewQuery { message_id }) = query?;
    let id = message_id.clone();
    let loaded = tokio::task::spawn_blocking(move || load(&app.settings.logview_dir, &id, app.settings.timezone)).await;
    match loaded.map_err(anyhow::Error::from).flatten() {
        Ok(Some(view)) => success(view),
        Ok(None) => Err(ApiError::NotFound(format!("Logview not found: {message_id}"))),
        Err(error) => {
            tracing::error!(message_id, "读取 Logview 失败: {error:#}");
            Err(ApiError::Http(StatusCode::INTERNAL_SERVER_ERROR, "读取 Logview 失败".into()))
        }
    }
}

fn load(dir: &Path, message_id: &str, tz: Tz) -> anyhow::Result<Option<Logview>> {
    let Some(frame) = find(dir, message_id)? else { return Ok(None) };
    let tree = decode(&frame[4..], tz)?;
    Ok(Some(Logview {
        message: RawValue::from_string(render(&tree.messages))?,
        message_id: tree.message_id.into_owned(),
        domain: tree.domain.into_owned(),
        ip: tree.ip.into_owned(),
        host_name: tree.host_name.into_owned(),
        root_message_id: tree.root_message_id.into_owned(),
        parent_message_id: tree.parent_message_id.into_owned(),
        thread_name: tree.thread_name.into_owned(),
    }))
}
