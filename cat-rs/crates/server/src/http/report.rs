use axum::extract::rejection::QueryRejection;
use axum::extract::{Query, State};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::atomic::Ordering;

use super::response::{ApiError, ApiResult, success};
use crate::app::AppState;
use crate::report::aggregator::HourState;
use crate::report::extended::{Point, add_point};
use crate::report::history::{Span, trend_key};
use crate::report::model::{NamedStat, ReportKind};
use crate::time::{hour_of, now_ms, parse_period, period_text};

#[derive(Deserialize)]
pub struct OverviewQuery {
    pub period: Option<String>,
    #[serde(rename = "reportType")]
    pub report_type: Option<String>,
}

#[derive(Deserialize)]
pub struct ReportQuery {
    pub domain: String,
    pub period: Option<String>,
    #[serde(rename = "reportType")]
    pub report_type: Option<String>,
    /// 机器 IP，或 `group:分组名`。
    ip: Option<String>,
    /// 按类型汇总，含分位数。
    #[serde(default)]
    grouped: bool,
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
pub fn hour(app: &AppState, period: Option<&str>) -> Result<i64, ApiError> {
    match period {
        None | Some("") => Ok(hour_of(now_ms())),
        Some(text) => parse_period(text, app.settings.timezone).ok_or_else(|| ApiError::bad_request(format!("period 格式不正确: {text}"))),
    }
}

/// `(周期, 起点, 终点)`。
pub fn range(app: &AppState, period: Option<&str>, report_type: Option<&str>) -> Result<(Span, i64, i64), ApiError> {
    let span = Span::parse(report_type).ok_or_else(|| ApiError::bad_request("reportType 只能是 hour、day、week、month"))?;
    let (from, to) = span.bounds(hour(app, period)?, app.settings.timezone);
    Ok((span, from, to))
}

pub async fn overview(State(app): State<AppState>, query: Result<Query<OverviewQuery>, QueryRejection>) -> ApiResult<Overview> {
    let Query(query) = query?;
    let (span, hour, end) = range(&app, query.period.as_deref(), query.report_type.as_deref())?;
    let counters = &app.counters;
    success(Overview {
        period: period_text(hour, app.settings.timezone),
        domains: if span == Span::Hour { app.reports.domains(hour).await } else { app.reports.domains_in(hour, end).await },
        received: counters.received.load(Ordering::Relaxed),
        lost: counters.lost_decode.load(Ordering::Relaxed) + counters.lost_time.load(Ordering::Relaxed),
        logview_dropped: app.logview.dropped(),
    })
}

pub async fn report(kind: ReportKind, app: AppState, query: Result<Query<ReportQuery>, QueryRejection>) -> ApiResult<Value> {
    let Query(query) = query?;
    let (span, from, to) = range(&app, query.period.as_deref(), query.report_type.as_deref())?;
    let ip = query.ip.as_deref().filter(|ip| !ip.is_empty() && *ip != "All");
    if span == Span::Hour && ip.is_none() && !query.grouped {
        return success(app.reports.query(kind, &query.domain, from).await.map_err(|e| ApiError::database(&e))?);
    }
    let mut state = app.reports.merged(span, kind, &query.domain, from, to).await.map_err(|e| ApiError::database(&e))?.state;
    if let Some(ip) = ip {
        let machines: Vec<String> = match ip.strip_prefix("group:") {
            Some(group) => app.ops().domain_groups.get(&query.domain).and_then(|g| g.get(group)).cloned().unwrap_or_default(),
            None => vec![ip.to_owned()],
        };
        if kind == ReportKind::Heartbeat {
            state.heartbeats.retain(|m, _| machines.contains(m));
        } else {
            let mut part = HourState::default();
            for m in machines.iter().filter_map(|m| state.machines.get(m)) {
                part.absorb(kind, &internal(m, kind)).map_err(|e| ApiError::database(&e.into()))?;
            }
            part.ips = state.ips;
            state = part;
        }
    }
    if query.grouped && matches!(kind, ReportKind::Transaction | ReportKind::Event) {
        let map = if kind == ReportKind::Transaction { &mut state.transactions } else { &mut state.events };
        for names in map.values_mut() {
            let mut total = NamedStat::default();
            names.values().for_each(|s| total.merge(s));
            *names = [("All".to_owned(), total)].into();
        }
    }
    success(state.content(kind, &query.domain, &period_text(from, app.settings.timezone), false))
}

fn internal(state: &HourState, kind: ReportKind) -> String {
    let mut only = HourState::default();
    only.transactions.clone_from(&state.transactions);
    only.events.clone_from(&state.events);
    only.problems.clone_from(&state.problems);
    only.content(kind, "", "", true).to_string()
}

#[derive(Deserialize)]
pub struct TrendQuery {
    pub report: String,
    pub domain: String,
    pub period: Option<String>,
    #[serde(rename = "reportType")]
    pub report_type: Option<String>,
    #[serde(rename = "type")]
    pub kind: Option<String>,
    pub name: Option<String>,
    /// 对比多少天前，或 `baseline`（前 7 天平均）。
    pub compare: Option<String>,
}

/// 小时内的分钟曲线：`(是否 gauge, 60 个点)`。
fn hourly_points(state: &HourState, report: &str, kind: Option<&str>, name: Option<&str>) -> (bool, Vec<Option<[f64; 3]>>) {
    let mut out = vec![None; 60];
    let mut gauge_any = false;
    let named = matches!(report, "transaction" | "event");
    for ((group, t, n), (gauge, points)) in &state.extra.series {
        let hit = if report == "problem" && kind.is_some() {
            // 问题的 name 形如 `类型:名称`，分钟曲线只按名称记录。
            group == "problem" && Some(t.as_str()) == kind && name.is_some_and(|full| full == n || full.ends_with(&format!(":{n}")))
        } else if named && name.is_none_or(|n| n == "*") {
            *group == format!("{report}Type") && kind.is_none_or(|k| k == t)
        } else {
            group == report && kind.is_none_or(|k| k == t) && name.is_none_or(|k| k == n)
        };
        if hit {
            gauge_any |= gauge;
            for (m, p) in points {
                if let Some(slot) = out.get_mut(*m as usize) {
                    add_point(slot.get_or_insert([0.0; 3]), *p, *gauge);
                }
            }
        }
    }
    (gauge_any, out)
}

fn sparse(points: &[Option<Point>]) -> Value {
    let map: serde_json::Map<String, Value> = points.iter().enumerate().filter_map(|(i, p)| p.map(|p| (i.to_string(), serde_json::json!(p)))).collect();
    map.into()
}

async fn compared(app: &AppState, q: &TrendQuery, hour: i64, kind: Option<&str>, name: Option<&str>) -> anyhow::Result<Vec<Option<Point>>> {
    let days: Vec<i64> = match q.compare.as_deref() {
        None | Some("") => return Ok(Vec::new()),
        Some("baseline") => (1..=7).collect(),
        Some(d) => vec![d.parse::<i64>().unwrap_or(1).clamp(1, 30)],
    };
    let snapshots = load_past(app, &q.domain, hour, &days).await?;
    Ok(average(&snapshots, &q.report, kind, name))
}

async fn load_past(app: &AppState, domain: &str, hour: i64, days: &[i64]) -> anyhow::Result<Vec<HourState>> {
    let mut out = Vec::new();
    for d in days {
        let s = app.reports.snapshot(ReportKind::Series, domain, hour - d * 24).await?;
        if !s.extra.series.is_empty() {
            out.push(s);
        }
    }
    Ok(out)
}

fn average(past: &[HourState], report: &str, kind: Option<&str>, name: Option<&str>) -> Vec<Option<Point>> {
    let mut sum = vec![None; 60];
    for s in past {
        for (slot, p) in sum.iter_mut().zip(hourly_points(s, report, kind, name).1) {
            if let Some(p) = p {
                add_point(slot.get_or_insert([0.0; 3]), p, false);
            }
        }
    }
    sum.into_iter().map(|p| p.map(|p| p.map(|v| v / past.len() as f64))).collect()
}

/// 曲线。小时模式按分钟，历史模式按小时或天。
pub async fn trend(State(app): State<AppState>, query: Result<Query<TrendQuery>, QueryRejection>) -> ApiResult<Value> {
    let Query(q) = query?;
    let kind = ReportKind::parse(&q.report).filter(|k| *k != ReportKind::Series).ok_or_else(|| ApiError::bad_request("report 不支持"))?;
    let (span, from, to) = range(&app, q.period.as_deref(), q.report_type.as_deref())?;
    let db = |e: anyhow::Error| ApiError::database(&e);
    if span != Span::Hour {
        let key = q.kind.as_deref().map(|t| trend_key(t, q.name.as_deref().unwrap_or("*")));
        return success(app.reports.merged(span, kind, &q.domain, from, to).await.map_err(db)?.trend(kind, key.as_deref()));
    }
    let state = app.reports.snapshot(ReportKind::Series, &q.domain, from).await.map_err(db)?;
    let buckets: Vec<String> = (0..60).map(|m| m.to_string()).collect();
    let whole_group = q.name.is_none() && matches!(kind, ReportKind::Business | ReportKind::Heartbeat);
    if whole_group {
        let days: Vec<i64> = match q.compare.as_deref() {
            None | Some("") => vec![],
            Some("baseline") => (1..=7).collect(),
            Some(d) => vec![d.parse::<i64>().unwrap_or(1).clamp(1, 30)],
        };
        let past = load_past(&app, &q.domain, from, &days).await.map_err(db)?;
        let series: Vec<Value> = state
            .extra
            .series
            .iter()
            .filter(|((g, t, _), _)| *g == q.report && q.kind.as_ref().is_none_or(|k| k == t))
            .map(|((_, t, n), (gauge, points))| {
                serde_json::json!({ "type": t, "name": n, "gauge": gauge, "points": points, "compare": sparse(&average(&past, &q.report, Some(t), Some(n))) })
            })
            .collect();
        return success(serde_json::json!({ "buckets": buckets, "series": series }));
    }
    let (gauge, points) = hourly_points(&state, &q.report, q.kind.as_deref(), q.name.as_deref());
    let before = compared(&app, &q, from, q.kind.as_deref(), q.name.as_deref()).await.map_err(db)?;
    success(serde_json::json!({ "buckets": buckets, "trend": { "gauge": gauge, "points": sparse(&points), "compare": sparse(&before) } }))
}
