//! 报表明细：耗时分布、分位数、机器分布、分级问题、业务看板、State 历史、健康度和告警摘要。
use std::collections::{BTreeMap, HashMap};

use axum::extract::rejection::QueryRejection;
use axum::extract::{Query, State};
use serde::Deserialize;
use serde_json::{Value, json};

use super::report::{machines, range};
use super::response::{ApiError, ApiResult, success};
use crate::alert::{custom_minutes, load, metric_minutes, value_of};
use crate::app::AppState;
use crate::expr::Expr;
use crate::ops::{BusinessItem, MetricRef, any};
use crate::report::aggregator::HourState;
use crate::report::detail::{Issue, Slice, lines};
use crate::report::extended::{Point, add_point};
use crate::report::history::Span;
use crate::report::model::{NamedStat, ReportKind, distribution};
use crate::report::service::STATE_DOMAIN;
use crate::time::{now_ms, period_text};

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct Q {
    domain: String,
    period: Option<String>,
    report_type: Option<String>,
    report: String,
    #[serde(rename = "type")]
    kind: String,
    name: String,
    ip: String,
    thread: String,
    /// 只看不低于这一档的问题。
    threshold: u64,
    dashboard: String,
    minutes: u32,
}

type Params = Result<Query<Q>, QueryRejection>;

fn db(e: anyhow::Error) -> ApiError {
    ApiError::database(&e)
}

impl Q {
    fn range(&self, app: &AppState) -> Result<(Span, i64, i64), ApiError> {
        range(app, self.period.as_deref(), self.report_type.as_deref())
    }

    async fn state(&self, app: &AppState, kind: ReportKind) -> Result<HourState, ApiError> {
        let (span, from, to) = self.range(app)?;
        Ok(app.reports.merged(span, kind, &self.domain, from, to).await.map_err(db)?.state)
    }
}

fn pick(state: &HourState, kind: ReportKind, t: &str, n: &str) -> NamedStat {
    let map = if kind == ReportKind::Event { &state.events } else { &state.transactions };
    let mut total = NamedStat::default();
    for names in map.iter().filter(|(k, _)| any(t) || *k == t).map(|(_, v)| v) {
        for s in names.iter().filter(|(k, _)| any(n) || *k == n).map(|(_, v)| v) {
            total.merge(s);
        }
    }
    total
}

fn brief(s: &NamedStat) -> Value {
    let i = s.to_item("", "");
    let mut v = json!({ "count": i.count, "failCount": i.fail_count, "failPercent": i.fail_percent, "avg": i.avg, "min": i.min, "max": i.max, "sum": i.sum,
        "std": s.std(), "sampleMessageId": i.sample_message_id });
    for (k, line) in lines(&s.durations) {
        v[k] = json!(line);
    }
    v
}

/// 一个类型或名称的统计明细。`name` 为空时附带下一层各项的扩展列。
pub async fn detail(State(app): State<AppState>, query: Params) -> ApiResult<Value> {
    let Query(q) = query?;
    let kind = ReportKind::parse(&q.report).filter(|k| matches!(k, ReportKind::Transaction | ReportKind::Event)).ok_or_else(|| ApiError::bad_request("report 不支持"))?;
    let (span, from, _) = q.range(&app)?;
    let whole = q.state(&app, kind).await?;
    let only = machines(&app, &q.domain, Some(&q.ip));
    let part = only.as_ref().map(|m| whole.only(m, kind));
    let state = part.as_ref().unwrap_or(&whole);

    let map = if kind == ReportKind::Event { &state.events } else { &state.transactions };
    let mut extra = serde_json::Map::new();
    let per = |s: &NamedStat| {
        json!({ "std": s.std(), "line50": crate::report::model::quantile(&s.durations, 5000), "line90": crate::report::model::quantile(&s.durations, 9000),
        "line999": crate::report::model::quantile(&s.durations, 9990), "line9999": crate::report::model::quantile(&s.durations, 9999) })
    };
    if any(&q.name) {
        match map.get(&q.kind) {
            Some(names) => names.iter().for_each(|(n, s)| {
                extra.insert(n.clone(), per(s));
            }),
            None if q.kind.is_empty() => map.keys().for_each(|t| {
                extra.insert(t.clone(), per(&pick(state, kind, t, "")));
            }),
            None => {}
        }
    }
    let stat = pick(state, kind, &q.kind, &q.name);
    let more = stat.detail.clone().unwrap_or_default();
    let mut hosts: Vec<(String, NamedStat)> = whole
        .machines
        .iter()
        .filter(|(ip, _)| only.as_ref().is_none_or(|m| m.contains(ip)))
        .map(|(ip, m)| (ip.clone(), pick(m, kind, &q.kind, &q.name)))
        .filter(|(_, s)| s.count > 0)
        .collect();
    hosts.sort_by_key(|(_, s)| std::cmp::Reverse(s.count));
    let hosts: Vec<Value> = hosts
        .iter()
        .map(|(ip, s)| {
            let mut v = brief(s);
            v["ip"] = json!(ip);
            v
        })
        .collect();
    let mut tp = BTreeMap::new();
    if span == Span::Hour && kind == ReportKind::Transaction && only.is_none() && app.ops().tp_for(&q.domain).contains(&q.kind) {
        let series = app.reports.snapshot(ReportKind::Series, &q.domain, from).await.map_err(db)?;
        let key = (q.kind.clone(), if any(&q.name) { "*".into() } else { q.name.clone() });
        if let Some(minutes) = series.tp.get(&key) {
            tp = minutes.iter().map(|(m, b)| (*m, lines(b))).collect();
        }
    }
    let mut codes: Vec<_> = more.codes.into_iter().collect();
    codes.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
    success(json!({
        "summary": brief(&stat),
        "failMessageId": more.fail,
        "longestMessageId": more.longest,
        "codes": codes.into_iter().map(|(code, count)| json!({ "code": code, "count": count })).collect::<Vec<_>>(),
        "distribution": distribution(&stat.durations),
        "machines": hosts,
        "tp": tp,
        "columns": extra,
    }))
}

fn issues_of<'a>(state: &'a HourState, only: Option<&Vec<String>>) -> Vec<(&'a str, &'a crate::report::detail::Issues)> {
    if state.machines.is_empty() {
        return if only.is_some() { Vec::new() } else { vec![("unknown", &state.issues)] };
    }
    state.machines.iter().filter(|(ip, _)| only.is_none_or(|m| m.contains(ip))).map(|(ip, m)| (ip.as_str(), &m.issues)).collect()
}

fn above(issue: &Issue, tier: u64) -> Slice {
    let mut out = Slice::default();
    for s in issue.tiers.range(tier..).map(|(_, s)| s) {
        out.count += s.count;
        out.message_ids.extend(s.message_ids.iter().take(10usize.saturating_sub(out.message_ids.len())).cloned());
    }
    out
}

fn add(map: &mut BTreeMap<String, Slice>, key: &str, s: &Slice) {
    let into = map.entry(key.to_owned()).or_default();
    into.count += s.count;
    let room = 10usize.saturating_sub(into.message_ids.len());
    into.message_ids.extend(s.message_ids.iter().take(room).cloned());
}

fn ranked(map: BTreeMap<String, Slice>) -> Vec<Value> {
    let mut v: Vec<_> = map.into_iter().collect();
    v.sort_by_key(|(_, s)| std::cmp::Reverse(s.count));
    v.into_iter().map(|(k, s)| json!({ "name": k, "count": s.count, "messageIds": s.message_ids })).collect()
}

/// 原版口径的问题：error、各事务类型的失败、分级慢调用和心跳，可按机器、线程组下钻。
pub async fn problems(State(app): State<AppState>, query: Params) -> ApiResult<Value> {
    let Query(q) = query?;
    let (_, from, _) = q.range(&app)?;
    let whole = q.state(&app, ReportKind::Problem).await?;
    let only = machines(&app, &q.domain, Some(&q.ip));
    let mut merged: BTreeMap<(String, String), Issue> = BTreeMap::new();
    let (mut hosts, mut threads, mut minutes) = (BTreeMap::new(), BTreeMap::new(), BTreeMap::<u32, Slice>::new());
    let mut all_threads: BTreeMap<String, u64> = BTreeMap::new();
    for (ip, issues) in issues_of(&whole, only.as_ref()) {
        for ((t, n), issue) in issues {
            for (thread, slots) in &issue.threads {
                *all_threads.entry(thread.clone()).or_default() += slots.values().map(|s| s.count).sum::<u64>();
            }
            let long = t.starts_with("long-");
            let mut one = issue.clone();
            if long {
                one.tiers.retain(|tier, _| *tier >= q.threshold);
            }
            if !q.thread.is_empty() {
                one.threads.retain(|g, _| *g == q.thread);
                let mut s = Slice::default();
                for m in one.threads.values().flat_map(|m| m.values()) {
                    s.count += m.count;
                    s.message_ids.extend(m.message_ids.iter().take(10usize.saturating_sub(s.message_ids.len())).cloned());
                }
                if s.count == 0 {
                    continue;
                }
                one.tiers = BTreeMap::from([(0, s)]);
            }
            if one.count() == 0 {
                continue;
            }
            if (q.kind.is_empty() || q.kind == *t) && (q.name.is_empty() || q.name == *n) && !(q.kind.is_empty() && t == "heartbeat") {
                add(&mut hosts, ip, &above(&one, 0));
                for (g, slots) in &one.threads {
                    for (m, s) in slots {
                        add(&mut threads, g, &Slice { count: s.count, message_ids: s.message_ids.iter().take(1).cloned().collect() });
                        let slot = minutes.entry(*m).or_default();
                        slot.count += s.count;
                        let room = 60usize.saturating_sub(slot.message_ids.len());
                        slot.message_ids.extend(s.message_ids.iter().take(room).cloned());
                    }
                }
            }
            merged.entry((t.clone(), n.clone())).or_default().merge(&one);
        }
    }
    // 旧数据或没有 IP 的上报只在汇总里。
    if only.is_none() && q.thread.is_empty() {
        for (k, issue) in &whole.issues {
            let have = merged.get(k).map_or(0, Issue::count);
            let kept = if k.0.starts_with("long-") { issue.tiers.range(q.threshold..).map(|(_, s)| s.count).sum() } else { issue.count() };
            if kept > have {
                let mut one = issue.clone();
                one.tiers.retain(|tier, _| !k.0.starts_with("long-") || *tier >= q.threshold);
                merged.insert(k.clone(), one);
            }
        }
    }
    let mut items: Vec<_> = merged.into_iter().filter(|((t, _), _)| q.kind.is_empty() || *t == q.kind).collect();
    items.sort_by_key(|((t, _), i)| (t.clone(), std::cmp::Reverse(i.count())));
    let items: Vec<Value> = items
        .into_iter()
        .map(|((t, n), i)| {
            let tiers: BTreeMap<u64, u64> = i.tiers.iter().map(|(k, s)| (*k, s.count)).collect();
            json!({ "type": t, "name": n, "count": i.count(), "tiers": tiers, "messageIds": above(&i, 0).message_ids })
        })
        .collect();
    let tiers: BTreeMap<_, _> = app.ops().tiers(&q.domain).into_iter().collect();
    success(json!({ "period": period_text(from, app.settings.timezone), "ips": whole.ips, "tiers": tiers, "items": items,
        "machines": ranked(hosts), "threads": ranked(threads), "allThreads": all_threads, "minutes": minutes }))
}

type Line = BTreeMap<String, f64>;
type Past = HashMap<String, (bool, BTreeMap<String, Point>)>;

/// 一次请求里按需加载各应用的业务曲线，标签已合并。
struct Metrics<'a> {
    app: &'a AppState,
    range: (Span, i64, i64),
    hours: HashMap<(String, i64), HourState>,
    past: HashMap<String, Past>,
    buckets: Vec<String>,
}

impl Metrics<'_> {
    fn hourly(&self) -> bool {
        self.range.0 == Span::Hour
    }

    async fn fetch(&mut self, domain: &str) -> anyhow::Result<()> {
        let (span, from, to) = self.range;
        if self.hourly() {
            load(self.app, &mut self.hours, domain, from).await?;
        } else if !self.past.contains_key(domain) {
            let merged = self.app.reports.merged(span, ReportKind::Business, domain, from, to).await?;
            self.buckets = merged.buckets().to_vec();
            let mut lines: HashMap<String, (bool, BTreeMap<String, Point>)> = HashMap::new();
            let gauges: Vec<&String> = merged.state.metrics.iter().filter(|(_, m)| m.kind == "latest").map(|((n, _), _)| n).collect();
            for (_, name, points) in merged.trends() {
                let gauge = gauges.iter().any(|g| *g == name);
                let line = lines.entry(name.to_owned()).or_insert((gauge, BTreeMap::new()));
                for (k, p) in points {
                    add_point(line.1.entry(k.clone()).or_default(), *p, gauge);
                }
            }
            self.past.insert(domain.to_owned(), lines);
        }
        Ok(())
    }

    async fn raw(&mut self, domain: &str, id: &str, metric: &str) -> anyhow::Result<Line> {
        self.fetch(domain).await?;
        let (gauge, points) = if self.hourly() {
            let (g, p) = metric_minutes(load(self.app, &mut self.hours, domain, self.range.1).await?, id);
            (g, p.into_iter().map(|(m, p)| (m.to_string(), p)).collect())
        } else {
            self.past[domain].get(id).cloned().unwrap_or_default()
        };
        Ok(points.into_iter().map(|(k, p)| (k, value_of(if gauge { "sum" } else { metric }, p))).collect())
    }

    async fn line(&mut self, item: &BusinessItem) -> anyhow::Result<Line> {
        if item.expression.is_empty() {
            return self.raw(&item.domain, &item.id, &item.show).await;
        }
        if self.hourly() {
            let m = custom_minutes(self.app, &mut self.hours, item, self.range.1).await?;
            return Ok(m.into_iter().map(|(m, v)| (m.to_string(), v)).collect());
        }
        let Ok(e) = Expr::parse(&item.expression) else { return Ok(Line::new()) };
        let mut inputs = HashMap::new();
        for r in e.refs().into_iter().filter(|r| r.len() == 3) {
            inputs.insert(r.to_vec(), self.raw(&r[0], &r[1], &r[2]).await?);
        }
        Ok(crate::alert::compute(&e, &inputs))
    }
}

/// 已定义的业务指标或跨应用看板。
pub async fn business(State(app): State<AppState>, query: Params) -> ApiResult<Value> {
    let Query(q) = query?;
    let scope = q.range(&app)?;
    let ops = app.ops();
    let refs: Vec<MetricRef> = if q.dashboard.is_empty() {
        ops.business.iter().filter(|b| b.domain == q.domain).map(|b| MetricRef { domain: b.domain.clone(), id: b.id.clone() }).collect()
    } else {
        ops.dashboards.get(&q.dashboard).cloned().ok_or_else(|| ApiError::NotFound(format!("看板不存在: {}", q.dashboard)))?
    };
    let mut metrics = Metrics { app: &app, range: scope, hours: HashMap::new(), past: HashMap::new(), buckets: (0..60).map(|m| m.to_string()).collect() };
    metrics.fetch(&q.domain).await.map_err(db)?;
    let mut items: Vec<BusinessItem> =
        refs.into_iter().map(|r| ops.business_item(&r.domain, &r.id).cloned().unwrap_or(BusinessItem { domain: r.domain, id: r.id, ..Default::default() })).collect();
    items.sort_by_key(|i| i.order);
    let mut series = Vec::new();
    for i in items {
        let points = metrics.line(&i).await.map_err(db)?;
        let average = !i.expression.is_empty() || i.show == "avg";
        let sum: f64 = points.values().sum();
        series.push(json!({ "domain": i.domain, "id": i.id, "title": if i.title.is_empty() { &i.id } else { &i.title }, "unit": i.unit, "show": i.show,
            "custom": !i.expression.is_empty(), "total": if average { sum / points.len().max(1) as f64 } else { sum }, "points": points }));
    }
    success(json!({ "buckets": metrics.buckets, "series": series }))
}

/// State 报表：各节点的流量、丢失、延迟和各应用的上报量。
pub async fn state_history(State(app): State<AppState>, query: Params) -> ApiResult<Value> {
    let Query(q) = query?;
    let (span, from, to) = q.range(&app)?;
    crate::cluster::record_state(&app, now_ms());
    type Lines = BTreeMap<(String, String), BTreeMap<String, Point>>;
    let mut lines = Lines::new();
    let buckets: Vec<String>;
    if span == Span::Hour {
        buckets = (0..60).map(|m| m.to_string()).collect();
        let s = app.reports.snapshot(ReportKind::State, STATE_DOMAIN, from).await.map_err(db)?;
        lines = s.extra.series.into_iter().map(|((_, t, n), (_, p))| ((t, n), p.into_iter().map(|(m, p)| (m.to_string(), p)).collect())).collect();
    } else {
        let merged = app.reports.merged(span, ReportKind::State, STATE_DOMAIN, from, to).await.map_err(db)?;
        buckets = merged.buckets().to_vec();
        lines.extend(merged.trends().map(|(t, n, p)| ((t.to_owned(), n.to_owned()), p.clone())));
    }
    let total = |p: &BTreeMap<String, Point>| p.values().fold([0.0; 3], |a, b| [a[0] + b[0], a[1] + b[1], a[2] + b[2]]);
    let mut nodes: BTreeMap<String, BTreeMap<String, BTreeMap<String, Point>>> = BTreeMap::new();
    let mut domains = Vec::new();
    for ((t, n), p) in lines {
        if t == "domain" {
            let (domain, node) = n.rsplit_once('@').unwrap_or((&n, ""));
            let s = total(&p);
            domains.push((s[2], json!({ "domain": domain, "node": node, "received": s[0], "bytes": s[2] })));
        } else {
            nodes.entry(t).or_default().insert(n, p);
        }
    }
    domains.sort_by(|a, b| b.0.total_cmp(&a.0));
    let nodes: Vec<Value> = nodes
        .into_iter()
        .map(|(node, m)| {
            let sum = |k: &str| m.get(k).map(total).unwrap_or_default();
            let (n, d) = (sum("node"), sum("delay"));
            json!({ "node": node, "received": n[0], "lost": n[1], "bytes": n[2], "avgDelay": if d[0] > 0.0 { d[2] / d[0] } else { 0.0 },
                "logviewDropped": sum("dumpLoss")[0], "traffic": m.get("node"), "delay": m.get("delay") })
        })
        .collect();
    success(
        json!({ "period": period_text(from, app.settings.timezone), "buckets": buckets, "nodes": nodes, "domains": domains.into_iter().take(1000).map(|d| d.1).collect::<Vec<_>>() }),
    )
}

/// 单个应用最近若干分钟的健康度，可跨小时。对应原版 `/cat/r/top?op=health`。
pub async fn health(State(app): State<AppState>, query: Params) -> ApiResult<Value> {
    let Query(q) = query?;
    if q.domain.is_empty() {
        return Err(ApiError::bad_request("缺少 domain"));
    }
    let span = i64::from(if q.minutes == 0 { 10 } else { q.minutes.min(1440) });
    let end = match q.period.as_deref() {
        None | Some("") => now_ms().div_euclid(60_000) + 1,
        // 指定小时时取该小时的末尾。
        Some(p) => (super::report::hour(&app, Some(p))? + 1) * 60,
    };
    let mut cache = HashMap::new();
    let mut metrics: BTreeMap<String, Vec<Value>> = BTreeMap::new();
    let mut errors: Vec<Value> = Vec::new();
    for m in end - span..end {
        let s = load(&app, &mut cache, &q.domain, m.div_euclid(60)).await.map_err(db)?;
        let slot = m.rem_euclid(60) as u32;
        let time = crate::alert::local(&app, m * 60_000).format("%Y-%m-%dT%H:%M").to_string();
        for k in ["url", "service", "call", "sql", "cache"] {
            let p = s.extra.series.get(&("health".into(), k.into(), String::new())).and_then(|(_, p)| p.get(&slot)).copied().unwrap_or_default();
            metrics.entry(k.into()).or_default().push(json!({ "time": time, "count": p[0], "failCount": p[1], "avg": value_of("avg", p) }));
        }
        let e = s.extra.series.get(&("error".into(), String::new(), String::new())).and_then(|(_, p)| p.get(&slot)).map_or(0.0, |p| p[0]);
        errors.push(json!({ "time": time, "count": e }));
    }
    success(json!({ "domain": q.domain, "minutes": span, "errors": errors, "metrics": metrics }))
}

/// 某应用一段时间的告警，以及同期的异常、失败、慢调用和依赖异常。
pub async fn alert_summary(State(app): State<AppState>, query: Params) -> ApiResult<Value> {
    let Query(q) = query?;
    if q.domain.is_empty() {
        return Err(ApiError::bad_request("缺少 domain"));
    }
    let (span, from, to) = q.range(&app)?;
    let (a, b) = crate::alert::bounds(&app, from, to);
    let alerts = crate::alert::records(&app.db, a, b, &q.domain).await.map_err(db)?;
    let config = app.alerts();
    let problems = app.reports.merged(span, ReportKind::Problem, &q.domain, from, to).await.map_err(db)?.state;
    let mut groups: BTreeMap<&str, Vec<(u64, Value)>> = BTreeMap::new();
    for ((t, n), i) in &problems.issues {
        let group = match t.as_str() {
            "heartbeat" => continue,
            "error" if config.excluded(&q.domain, n) => continue,
            "error" => "errors",
            t if t.starts_with("long-") => t,
            _ => "failures",
        };
        let c = i.count();
        groups.entry(group).or_default().push((c, json!({ "type": t, "name": n, "count": c, "sampleMessageId": above(i, 0).message_ids.first() })));
    }
    let deps = app.reports.merged(span, ReportKind::Dependency, &q.domain, from, to).await.map_err(db)?.state;
    for ((t, target, ..), s) in &deps.extra.dependency {
        let health = super::analysis::health(&app, t, &q.domain, target, s);
        if health != "ok" {
            let mut v = brief(s);
            (v["type"], v["name"], v["health"]) = (json!(t), json!(target), json!(health));
            groups.entry("dependencies").or_default().push((s.fail, v));
        }
    }
    let groups: BTreeMap<_, _> = groups
        .into_iter()
        .map(|(g, mut v)| {
            v.sort_by_key(|(c, _)| std::cmp::Reverse(*c));
            (g, v.into_iter().take(10).map(|(_, v)| v).collect::<Vec<_>>())
        })
        .collect();
    success(json!({ "domain": q.domain, "period": period_text(from, app.settings.timezone), "alerts": alerts, "related": groups }))
}
