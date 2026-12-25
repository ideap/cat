use std::time::Duration;

use anyhow::Context;
use axum::extract::State;
use tokio::time::timeout;

use super::response::{ApiError, ApiResult, success};
use crate::app::AppState;

pub async fn live() -> ApiResult<&'static str> {
    success("up")
}

pub async fn ready(State(app): State<AppState>) -> ApiResult<&'static str> {
    let ping = timeout(Duration::from_secs(1), sqlx::query("SELECT 1").execute(&app.db.pool)).await;
    ping.context("1 秒内没有响应").and_then(|result| Ok(result?)).map_err(|e| ApiError::database(&e))?;
    success("up")
}
