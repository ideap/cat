use axum::extract::rejection::QueryRejection;
use axum::extract::{Query, State};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::atomic::Ordering;

use super::response::{ApiError, ApiResult, success};
use crate::app::AppState;
use crate::report::model::ReportKind;
use crate::time::{hour_of, now_ms, parse_period, period_text};

#[derive(Deserialize)]
pub struct OverviewQuery {
    period: Option<String>,
}

#[derive(Deserialize)]
pub struct ReportQuery {
    domain: String,
    period: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Overview {
    period: String,
    domains: Vec<String>,
    received: u64,
    lost: u64,
    logview_dropped: u64,
}

/// 缺省或空串取当前小时。
fn hour(app: &AppState, period: Option<&str>) -> Result<i64, ApiError> {
    match period {
        None | Some("") => Ok(hour_of(now_ms())),
        Some(text) => parse_period(text, app.settings.timezone).ok_or_else(|| ApiError::bad_request(format!("period 格式不正确: {text}"))),
    }
}

pub async fn overview(State(app): State<AppState>, query: Result<Query<OverviewQuery>, QueryRejection>) -> ApiResult<Overview> {
    let hour = hour(&app, query?.period.as_deref())?;
    let counters = &app.counters;
    success(Overview {
        period: period_text(hour, app.settings.timezone),
        domains: app.reports.domains(hour).await,
        received: counters.received.load(Ordering::Relaxed),
        lost: counters.lost_decode.load(Ordering::Relaxed) + counters.lost_time.load(Ordering::Relaxed),
        logview_dropped: app.logview.dropped(),
    })
}

pub async fn report(kind: ReportKind, app: AppState, query: Result<Query<ReportQuery>, QueryRejection>) -> ApiResult<Value> {
    let Query(query) = query?;
    let hour = hour(&app, query.period.as_deref())?;
    success(app.reports.query(kind, &query.domain, hour).await.map_err(|e| ApiError::database(&e))?)
}
