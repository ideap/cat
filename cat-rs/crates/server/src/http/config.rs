use axum::Json;
use axum::extract::State;
use axum::extract::rejection::JsonRejection;
use serde_json::{Map, Value, json};

use super::response::{ApiError, ApiResult, success};
use crate::app::AppState;

fn view(app: &AppState) -> Value {
    let (settings, runtime) = (&app.settings, app.runtime());
    json!({
        "tcpPort": settings.tcp_port,
        "httpPort": settings.http_port,
        "advertiseIp": runtime.advertise_ip,
        "logviewDir": settings.logview_dir.to_string_lossy(),
        "logviewKeepHours": runtime.logview_keep_hours,
        "sample": runtime.sample,
        "longTransactionMs": runtime.long_transaction_ms,
    })
}

pub async fn query(State(app): State<AppState>) -> ApiResult<Value> {
    success(view(&app))
}

pub async fn update(State(app): State<AppState>, body: Result<Json<Map<String, Value>>, JsonRejection>) -> ApiResult<Value> {
    let Json(incoming) = body?;
    app.update_runtime(|current| current.merged(&incoming)).await.map_err(|e| ApiError::database(&e))?.map_err(ApiError::bad_request)?;
    success(view(&app))
}
