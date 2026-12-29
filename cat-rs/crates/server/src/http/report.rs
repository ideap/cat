use axum::extract::rejection::QueryRejection;
use axum::extract::{Query, State};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::atomic::Ordering;

use super::response::{ApiError, ApiResult, success};
use crate::app::AppState;
use crate::report::aggregator::HourState;
use crate::report::extended::{Point, add_point, is_exception};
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

/// `(周期, 起点, 终点)`。自定义范围的终点不含在内，最长 92 天。
pub fn range(app: &AppState, period: Option<&str>, report_type: Option<&str>) -> Result<(Span, i64, i64), ApiError> {
    if let Some(end) = report_type.and_then(|t| t.strip_prefix("custom")) {
        let (from, to) = (hour(app, period)?, hour(app, Some(end.trim_start_matches('_')))?);
        if end.is_empty() || end == "_" || to <= from || to - from > 92 * 24 {
            return Err(ApiError::bad_request("自定义范围需要晚于起点的 end，且不超过 92 天"));
        }
        return Ok((Span::Custom, from, to));
    }
    let span = Span::parse(report_type).ok_or_else(|| ApiError::bad_request("reportType 只能是 hour、day、week、month、custom"))?;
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
    let mut state = scoped(&app, kind, &query.domain, (span, from, to), ip).await?;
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

/// `ip` 是机器或 `group:分组名`。
pub fn machines(app: &AppState, domain: &str, ip: Option<&str>) -> Option<Vec<String>> {
    let ip = ip.filter(|ip| !ip.is_empty() && *ip != "All")?;
    Some(match ip.strip_prefix("group:") {
        Some(group) => app.ops().domain_groups.get(domain).and_then(|g| g.get(group)).cloned().unwrap_or_default(),
        None => vec![ip.to_owned()],
    })
}

pub async fn scoped(app: &AppState, kind: ReportKind, domain: &str, (span, from, to): (Span, i64, i64), ip: Option<&str>) -> Result<HourState, ApiError> {
    let state = app.reports.merged(span, kind, domain, from, to).await.map_err(|e| ApiError::database(&e))?.state;
    Ok(match machines(app, domain, ip) {
        Some(m) => state.only(&m, kind),
        None => state,
    })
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
    pub ip: Option<String>,
}

/// 历史曲线由各类问题的原有趋势键合成。
fn issue_trend(m: &crate::report::history::Merged, kind: &str, name: &str) -> Value {
    let mut points: std::collections::BTreeMap<&String, Point> = Default::default();
    for (t, n, line) in m.trends() {
        let hit = if t == "failure" {
            n.strip_prefix(kind).and_then(|r| r.strip_prefix(':')).is_some_and(|r| name == "*" || r == name)
        } else if t.starts_with("long-") {
            t == kind && n == name
        } else {
            (t == kind || (kind == "error" && is_exception(t))) && (name == "*" || n.split_once(':').is_some_and(|(_, r)| r == name))
        };
        if hit {
            line.iter().for_each(|(b, p)| add_point(points.entry(b).or_default(), *p, false));
        }
    }
    serde_json::json!({ "buckets": m.buckets(), "trend": { "gauge": false, "points": points } })
}

/// 小时内的分钟曲线：`(是否 gauge, 60 个点)`。
pub fn hourly_points(state: &HourState, report: &str, kind: Option<&str>, name: Option<&str>) -> (bool, Vec<Option<[f64; 3]>>) {
    let mut out = vec![None; 60];
    let mut gauge_any = false;
    let named = matches!(report, "transaction" | "event");
    for ((group, t, n), (gauge, points)) in &state.extra.series {
        let hit = if report == "issue" {
            // 原版口径：error 合并各类异常，事务类型对应它的失败。
            group == "problem"
                && kind.is_some_and(|k| k == t || (k == "error" && is_exception(t)) || (t == "failure" && !k.starts_with("long-") && !matches!(k, "error" | "heartbeat")))
                && name.is_none_or(|k| k == "*" || k == n)
        } else if report == "storage" && name.is_some_and(|w| !w.contains(';')) {
            group == "storage" && kind.is_none_or(|k| k == t) && n.split(';').next() == name
        } else if report == "problem" && name == Some("*") {
            group == "problem" && kind.is_none_or(|k| k == t)
        } else if report == "problem" && kind.is_some() {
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

pub fn sparse(points: &[Option<Point>]) -> Value {
    let map: serde_json::Map<String, Value> = points.iter().enumerate().filter_map(|(i, p)| p.map(|p| (i.to_string(), serde_json::json!(p)))).collect();
    map.into()
}

fn past_days(app: &AppState, compare: Option<&str>) -> Vec<(i64, f64)> {
    match compare {
        None | Some("") => Vec::new(),
        Some("baseline") => app.ops().weights(),
        Some(d) => vec![(d.parse::<i64>().unwrap_or(1).clamp(1, 90), 1.0)],
    }
}

async fn minutes_of(app: &AppState, domain: &str, hour: i64, only: Option<&[String]>) -> anyhow::Result<HourState> {
    Ok(match only {
        Some(m) => app.reports.snapshot(ReportKind::MachineSeries, domain, hour).await?.only(m, ReportKind::Series),
        None => app.reports.snapshot(ReportKind::Series, domain, hour).await?,
    })
}

type Past = Vec<(HourState, f64)>;

fn average(past: &Past, report: &str, kind: Option<&str>, name: Option<&str>) -> Vec<Option<Point>> {
    let mut sum = vec![None; 60];
    let mut weight = 0.0;
    for (s, w) in past {
        weight += w;
        for (slot, p) in sum.iter_mut().zip(hourly_points(s, report, kind, name).1) {
            if let Some(p) = p {
                add_point(slot.get_or_insert([0.0; 3]), p.map(|v| v * w), false);
            }
        }
    }
    sum.into_iter().map(|p| p.map(|p| p.map(|v| v / weight))).collect()
}

/// 曲线。小时模式按分钟，历史模式按小时或天。
pub async fn trend(State(app): State<AppState>, query: Result<Query<TrendQuery>, QueryRejection>) -> ApiResult<Value> {
    let Query(q) = query?;
    let kind = ReportKind::parse(if q.report == "issue" { "problem" } else { &q.report })
        .filter(|k| k.has_history() && *k != ReportKind::State)
        .ok_or_else(|| ApiError::bad_request("report 不支持"))?;
    let (span, from, to) = range(&app, q.period.as_deref(), q.report_type.as_deref())?;
    let db = |e: anyhow::Error| ApiError::database(&e);
    let only = machines(&app, &q.domain, q.ip.as_deref()).filter(|_| matches!(kind, ReportKind::Transaction | ReportKind::Event | ReportKind::Problem));
    if span != Span::Hour {
        let merged = match &only {
            Some(m) => app.reports.build_for(span, kind, &q.domain, from, to, Some(m)).await,
            None => app.reports.merged(span, kind, &q.domain, from, to).await,
        }
        .map_err(db)?;
        if kind == ReportKind::Heartbeat && q.name.is_none() {
            return success(merged.heartbeat(q.kind.as_deref()));
        }
        if q.report == "issue" {
            return success(issue_trend(&merged, q.kind.as_deref().unwrap_or_default(), q.name.as_deref().unwrap_or("*")));
        }
        let key = q.kind.as_deref().map(|t| trend_key(t, q.name.as_deref().unwrap_or("*")));
        return success(merged.trend(kind, key.as_deref()));
    }
    let state = minutes_of(&app, &q.domain, from, only.as_deref()).await.map_err(db)?;
    let mut past = Past::new();
    for (d, w) in past_days(&app, q.compare.as_deref()) {
        let s = minutes_of(&app, &q.domain, from - d * 24, only.as_deref()).await.map_err(db)?;
        if !s.extra.series.is_empty() {
            past.push((s, w));
        }
    }
    let buckets: Vec<String> = (0..60).map(|m| m.to_string()).collect();
    let whole_group = q.name.is_none() && matches!(kind, ReportKind::Business | ReportKind::Heartbeat);
    if whole_group {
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
    let before = average(&past, &q.report, q.kind.as_deref(), q.name.as_deref());
    success(serde_json::json!({ "buckets": buckets, "trend": { "gauge": gauge, "points": sparse(&points), "compare": sparse(&before) } }))
}
