//! 跨应用报表：异常大盘、拓扑、依赖、Storage 大盘、统计排行、缓存、报表容量。
use std::collections::{BTreeMap, BTreeSet};

use axum::extract::rejection::QueryRejection;
use axum::extract::{Query, State};
use serde::Deserialize;
use serde_json::{Value, json};

use super::report::range;
use super::response::{ApiError, ApiResult, success};
use crate::app::AppState;
use crate::report::aggregator::HourState;
use crate::report::extended::{heartbeat_jars, heartbeat_values, is_cache, is_call, is_exception, is_service, link_items};
use crate::report::history::Span;
use crate::report::model::{NamedStat, ReportKind};
use crate::time::period_text;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Scope {
    period: Option<String>,
    report_type: Option<String>,
    domain: Option<String>,
    #[serde(rename = "type")]
    kind: Option<String>,
    keyword: Option<String>,
}

type ScopeQuery = Result<Query<Scope>, QueryRejection>;

fn db(error: anyhow::Error) -> ApiError {
    ApiError::database(&error)
}

impl Scope {
    fn range(&self, app: &AppState) -> Result<(Span, i64, i64), ApiError> {
        range(app, self.period.as_deref(), self.report_type.as_deref())
    }

    fn domain(&self) -> &str {
        self.domain.as_deref().unwrap_or_default()
    }

    /// 范围内每个应用的一份报表。
    async fn each(&self, app: &AppState, kind: ReportKind) -> Result<Vec<(String, HourState)>, ApiError> {
        let (span, from, to) = self.range(app)?;
        let mut out = Vec::new();
        let ops = app.ops();
        for domain in app.reports.domains_in(from, to).await.into_iter().filter(|d| !ops.ignored_domains.contains(d)).take(ops.limits.max_domains) {
            let state = app.reports.merged(span, kind, &domain, from, to).await.map_err(db)?.state;
            out.push((domain, state));
        }
        Ok(out)
    }
}

fn row(mut head: Value, s: &NamedStat) -> Value {
    let i = s.to_item("", "");
    for (k, v) in [
        ("count", json!(i.count)),
        ("failCount", json!(i.fail_count)),
        ("failPercent", json!(i.fail_percent)),
        ("avg", json!(i.avg)),
        ("max", json!(i.max)),
        ("line95", json!(i.line95)),
        ("line99", json!(i.line99)),
        ("sum", json!(i.sum)),
        ("sampleMessageId", json!(i.sample_message_id)),
    ] {
        head[k] = v;
    }
    head
}

fn total<'a>(stats: impl Iterator<Item = &'a NamedStat>) -> NamedStat {
    let mut all = NamedStat::default();
    stats.for_each(|s| all.merge(s));
    all
}

pub fn health(app: &AppState, kind: &str, from: &str, to: &str, s: &NamedStat) -> &'static str {
    let t = &app.ops().topology;
    if let Some(r) = t.rule(kind, from, to) {
        if s.count == 0 || (r.min_count > 0 && s.count <= r.min_count) {
            return "ok";
        }
        let avg = s.sum_us as f64 / 1000.0 / s.count.max(1) as f64;
        let over = |fail: u64, ms: f64| (fail > 0 && s.fail >= fail) || (ms > 0.0 && avg >= ms);
        return if over(r.error_fail, r.error_ms) {
            "error"
        } else if over(r.warning_fail, r.warning_ms) {
            "warning"
        } else {
            "ok"
        };
    }
    let percent = if s.count == 0 { 0.0 } else { s.fail as f64 * 100.0 / s.count as f64 };
    if s.fail > 0 && percent >= t.error_percent {
        "error"
    } else if s.fail > 0 && percent >= t.warning_percent {
        "warning"
    } else {
        "ok"
    }
}

/// 异常大盘：每个应用的异常数与每分钟分布。
pub async fn top(State(app): State<AppState>, query: ScopeQuery) -> ApiResult<Value> {
    let Query(q) = query?;
    let (span, from, to) = q.range(&app)?;
    let (ops, alerts) = (app.ops(), app.alerts());
    let mut items = Vec::new();
    for domain in app.reports.domains_in(from, to).await.into_iter().filter(|d| !ops.ignored_domains.contains(d)).take(ops.limits.max_domains) {
        let problems = app.reports.merged(span, ReportKind::Problem, &domain, from, to).await.map_err(db)?.state;
        let group = ops.project(&domain).map(|p| p.group.clone()).unwrap_or_default();
        if q.keyword.as_deref().is_some_and(|k| !k.is_empty() && k != group) {
            continue;
        }
        let mut slow: BTreeMap<&str, u64> = BTreeMap::new();
        for ((t, _), i) in problems.issues.iter().filter(|((t, _), _)| t.starts_with("long-")) {
            *slow.entry(t).or_default() += i.count();
        }
        let mut hosts: BTreeMap<&str, u64> = BTreeMap::new();
        for (ip, m) in &problems.machines {
            let n: u64 = m.problems.iter().filter(|((s, _, n), _)| is_exception(s) && !alerts.excluded(&domain, n)).map(|(_, (c, _))| c).sum();
            if n > 0 {
                hosts.insert(ip, n);
            }
        }
        let mut errors: Vec<(&String, u64)> =
            problems.problems.iter().filter(|((s, _, n), _)| is_exception(s) && !alerts.excluded(&domain, n)).map(|((_, _, n), (c, _))| (n, *c)).collect();
        errors.sort_by_key(|(_, c)| std::cmp::Reverse(*c));
        let mut minutes = [0u64; 60];
        if span == Span::Hour && !errors.is_empty() {
            let series = app.reports.snapshot(ReportKind::Series, &domain, from).await.map_err(db)?;
            let by_name = !alerts.excludes.is_empty();
            for ((g, t, n), (_, points)) in &series.extra.series {
                if if by_name { g == "problem" && is_exception(t) && !alerts.excluded(&domain, n) } else { g == "error" } {
                    for (m, p) in points {
                        minutes[*m as usize % 60] += p[0] as u64;
                    }
                }
            }
        }
        let count: u64 = errors.iter().map(|(_, c)| c).sum();
        let detail: Vec<Value> = errors.iter().take(5).map(|(n, c)| json!({ "name": n, "count": c })).collect();
        items.push((count, json!({ "domain": domain, "group": group, "errors": count, "problems": problems.problems.values().map(|(c, _)| c).sum::<u64>(), "minutes": minutes.to_vec(), "detail": detail, "long": slow, "machines": hosts })));
    }
    items.sort_by_key(|(c, _)| std::cmp::Reverse(*c));
    success(json!({ "period": period_text(from, app.settings.timezone), "items": items.into_iter().map(|(_, v)| v).collect::<Vec<_>>() }))
}

/// 全量调用关系。调用方有记录时以调用方为准，否则用被调方记录的来源。
async fn edges(app: &AppState, q: &Scope) -> Result<BTreeMap<(String, String, String), NamedStat>, ApiError> {
    let mut out: BTreeMap<(String, String, String), NamedStat> = BTreeMap::new();
    for (domain, state) in q.each(app, ReportKind::Dependency).await? {
        for ((kind, target, ..), s) in &state.extra.dependency {
            out.entry((domain.clone(), kind.clone(), target.clone())).or_default().merge(s);
        }
    }
    let known: BTreeSet<_> = out.keys().cloned().collect();
    for (domain, state) in q.each(app, ReportKind::Cross).await? {
        for ((kind, caller, ..), s) in &state.extra.cross {
            let key = (caller.clone(), "RPC".to_owned(), domain.clone());
            if kind == "service" && caller != "unknown" && !known.contains(&key) {
                out.entry(key).or_default().merge(s);
            }
        }
    }
    Ok(out)
}

pub async fn topology(State(app): State<AppState>, query: ScopeQuery) -> ApiResult<Value> {
    let Query(q) = query?;
    let (_, from, _) = q.range(&app)?;
    let all = edges(&app, &q).await?;
    let focus = q.domain();
    let mut nodes: BTreeMap<String, (String, NamedStat)> = BTreeMap::new();
    let mut list = Vec::new();
    for ((caller, kind, target), s) in &all {
        if !focus.is_empty() && caller != focus && target != focus {
            continue;
        }
        let node_kind = if kind == "RPC" { "app" } else { kind.as_str() };
        nodes.entry(caller.clone()).or_insert_with(|| ("app".into(), NamedStat::default()));
        nodes.entry(target.clone()).or_insert_with(|| (node_kind.into(), NamedStat::default())).1.merge(s);
        list.push(row(json!({ "from": caller, "to": target, "type": kind, "health": health(&app, kind, caller, target, s) }), s));
    }
    let ops = app.ops();
    let nodes: Vec<Value> = nodes
        .iter()
        .map(|(id, (kind, s))| {
            let group = ops.project(id).map_or("", |p| p.group.as_str());
            row(json!({ "id": id, "kind": kind, "group": group, "health": health(&app, if kind == "app" { "RPC" } else { kind }, "", id, s) }), s)
        })
        .collect();
    success(json!({ "period": period_text(from, app.settings.timezone), "nodes": nodes, "edges": list, "columns": ops.topology.columns }))
}

pub async fn dependency(State(app): State<AppState>, query: ScopeQuery) -> ApiResult<Value> {
    let Query(q) = query?;
    let (_, from, _) = q.range(&app)?;
    let domain = q.domain();
    if domain.is_empty() {
        return Err(ApiError::bad_request("缺少 domain"));
    }
    let mut out = Vec::new();
    for ((caller, kind, target), s) in &edges(&app, &q).await? {
        if caller == domain {
            out.push(row(json!({ "direction": "out", "peer": target, "type": kind, "health": health(&app, kind, caller, target, s) }), s));
        } else if target == domain && kind == "RPC" {
            out.push(row(json!({ "direction": "in", "peer": caller, "type": kind, "health": health(&app, kind, caller, target, s) }), s));
        }
    }
    success(json!({ "domain": domain, "period": period_text(from, app.settings.timezone), "items": out }))
}

/// Storage 大盘：按数据库、缓存或被调服务汇总所有调用方。
pub async fn storage(State(app): State<AppState>, query: ScopeQuery) -> ApiResult<Value> {
    let Query(q) = query?;
    let (_, from, _) = q.range(&app)?;
    let category = q.kind.as_deref().filter(|k| !k.is_empty()).unwrap_or("SQL");
    let (ops, (_, _, to)) = (app.ops(), q.range(&app)?);
    let slow_ms = match category {
        "SQL" => 1000,
        "Cache" => 50,
        _ => 100,
    };
    let slow = |s: &NamedStat| s.durations.range(slow_ms..).map(|(_, n)| n).sum::<u64>();
    let meta = |id: &str| ops.storage_groups.iter().find(|g| g.id == id && crate::ops::hit(&g.kind, category));
    let wanted = q.keyword.as_deref().unwrap_or_default();
    let mut raised: BTreeMap<String, [u64; 2]> = BTreeMap::new();
    let (a, b) = crate::alert::bounds(&app, from, to);
    for r in crate::alert::records(&app.db, a, b, q.domain()).await.unwrap_or_default().into_iter().filter(|r| r.source == "storage" && r.level != "recovered") {
        // 内容形如 `应用 storage SQL/库;机器;操作 最近…`。
        if let Some((kind, target)) = r.content.split(' ').nth(2).and_then(|v| v.split_once('/'))
            && kind == category
        {
            raised.entry(target.split(';').next().unwrap_or_default().to_owned()).or_default()[usize::from(r.level == "error")] += 1;
        }
    }
    let mut summary: BTreeMap<String, NamedStat> = BTreeMap::new();
    let mut items = Vec::new();
    for (domain, state) in q.each(&app, ReportKind::Storage).await? {
        if !q.domain().is_empty() && q.domain() != domain {
            continue;
        }
        let links: crate::report::extended::Links =
            state.extra.storage.into_iter().filter(|((k, id, ..), _)| k == category && (wanted.is_empty() || meta(id).is_some_and(|g| g.group == wanted))).collect();
        for mut item in link_items(&links, false) {
            summary
                .entry(item.target.clone())
                .or_default()
                .merge(&links[&(item.stat.kind.clone(), item.target.clone(), item.host.clone(), item.local.clone(), item.stat.name.clone())]);
            let long = slow(&links[&(item.stat.kind.clone(), item.target.clone(), item.host.clone(), item.local.clone(), item.stat.name.clone())]);
            item.local = domain.clone();
            let mut v = json!(item);
            v["longCount"] = json!(long);
            items.push(v);
        }
    }
    items.sort_by_key(|i| std::cmp::Reverse(i["count"].as_u64()));
    let mut summary: Vec<_> = summary.iter().collect();
    summary.sort_by_key(|(_, s)| std::cmp::Reverse(s.count));
    let groups: BTreeSet<&str> = ops.storage_groups.iter().filter(|g| crate::ops::hit(&g.kind, category) && !g.group.is_empty()).map(|g| g.group.as_str()).collect();
    let summary: Vec<Value> = summary
        .into_iter()
        .map(|(id, s)| {
            let [warning, error] = raised.get(id).copied().unwrap_or_default();
            let g = meta(id).cloned().unwrap_or_default();
            row(
                json!({ "id": id, "health": health(&app, category, "", id, s), "longCount": slow(s), "title": g.title, "group": g.group, "link": g.link,
                "warningAlerts": warning, "errorAlerts": error }),
                s,
            )
        })
        .collect();
    success(json!({ "period": period_text(from, app.settings.timezone), "type": category, "longMs": slow_ms, "groups": groups, "summary": summary, "items": items }))
}

/// 缓存命中率。事件约定为 `Cache.<集群>`，名称含 `Hit`/`Missed`；也接受 `Cache.Result` 的 hit/miss。
pub async fn cache(State(app): State<AppState>, query: ScopeQuery) -> ApiResult<Value> {
    let Query(q) = query?;
    let (span, from, to) = q.range(&app)?;
    let events = app.reports.merged(span, ReportKind::Event, q.domain(), from, to).await.map_err(db)?.state;
    let calls = app.reports.merged(span, ReportKind::Transaction, q.domain(), from, to).await.map_err(db)?.state;
    let mut hits: BTreeMap<(String, String), (u64, u64)> = BTreeMap::new();
    for (kind, names) in events.events.iter().filter(|(k, _)| is_cache(k)) {
        for (name, s) in names {
            let (key, result) = name.rsplit_once(':').unwrap_or(("All", name));
            let entry = match result.to_ascii_lowercase().as_str() {
                "hit" => &mut hits.entry((kind.clone(), key.into())).or_default().0,
                "miss" | "missed" => &mut hits.entry((kind.clone(), key.into())).or_default().1,
                _ => continue,
            };
            *entry += s.count;
        }
    }
    let hits: Vec<Value> =
        hits.iter().map(|((t, k), (h, m))| json!({ "type": t, "name": k, "hit": h, "miss": m, "hitPercent": *h as f64 * 100.0 / (*h + *m).max(1) as f64 })).collect();
    let operations: Vec<Value> =
        calls.transactions.iter().filter(|(k, _)| is_cache(k)).flat_map(|(t, names)| names.iter().map(move |(n, s)| row(json!({ "type": t, "name": n }), s))).collect();
    success(json!({ "period": period_text(from, app.settings.timezone), "hits": hits, "operations": operations }))
}

fn is_gc(name: &str, young: bool) -> bool {
    if name == "jvm.younggc.count" || name == "jvm.fullgc.count" {
        return (name == "jvm.younggc.count") == young;
    }
    let Some(gc) = name.strip_prefix("GC.").filter(|g| g.ends_with("Count")) else { return false };
    let old = ["Old", "ConcurrentMarkSweep", "MarkSweep", "Full"].iter().any(|o| gc.contains(o));
    let is_young = !old && !gc.contains("Concurrent");
    is_young == young
}

pub async fn statistics(State(app): State<AppState>, query: ScopeQuery) -> ApiResult<Value> {
    let Query(q) = query?;
    let (_, from, to) = q.range(&app)?;
    let kind = q.kind.as_deref().filter(|k| !k.is_empty()).unwrap_or("service");
    let mut rows: Vec<(f64, Value)> = Vec::new();
    let filter = |s: &HourState, f: fn(&str) -> bool| total(s.transactions.iter().filter(|(t, _)| f(t)).flat_map(|(_, n)| n.values()));
    match kind {
        "service" | "client" => {
            let pick: fn(&str) -> bool = if kind == "service" { is_service } else { is_call };
            for (domain, s) in q.each(&app, ReportKind::Transaction).await? {
                let t = filter(&s, pick);
                if t.count > 0 {
                    let rate = t.fail as f64 / t.count as f64;
                    rows.push((rate, row(json!({ "domain": domain, "availability": 100.0 - rate * 100.0 }), &t)));
                }
            }
        }
        "heavy" => {
            for (domain, s) in q.each(&app, ReportKind::Matrix).await? {
                for ((part, entry, _, _, name), t) in s.extra.matrix.iter().filter(|(k, _)| k.0 != "Total") {
                    let calls = s.extra.matrix.get(&("Total".into(), entry.clone(), String::new(), String::new(), name.clone())).map_or(1, |c| c.count.max(1));
                    let ratio = t.count as f64 / calls as f64;
                    let per_call = t.sum_us as f64 / 1000.0 / calls as f64;
                    rows.push((
                        per_call,
                        row(json!({ "domain": domain, "type": entry, "name": name, "part": part, "calls": calls, "ratio": ratio, "perCall": per_call }), t),
                    ));
                }
            }
        }
        "utilization" => {
            let beats: BTreeMap<_, _> = q.each(&app, ReportKind::Heartbeat).await?.into_iter().collect();
            for (domain, s) in q.each(&app, ReportKind::Transaction).await? {
                let entry = filter(&s, |t| t == "URL" || is_service(t));
                let machines = s.ips.len().max(1) as f64;
                let values: Vec<Vec<(String, f64)>> = beats.get(&domain).map(|b| b.heartbeats.values().map(|h| heartbeat_values(&h.data)).collect()).unwrap_or_default();
                let avg = |f: &dyn Fn(&str) -> bool| {
                    let per: Vec<f64> = values.iter().filter_map(|v| v.iter().filter(|(n, _)| f(n)).map(|(_, x)| *x).reduce(|a, b| a + b)).collect();
                    (!per.is_empty()).then(|| per.iter().sum::<f64>() / per.len() as f64)
                };
                let qps = entry.count as f64 / ((to - from) * 3600) as f64;
                let mut out = row(json!({ "domain": domain, "machines": s.ips.len(), "qps": qps, "qpsPerMachine": qps / machines }), &entry);
                out["load"] = json!(avg(&|n| matches!(n, "System.LoadAverage" | "system.load.average")));
                out["youngGc"] = json!(avg(&|n| is_gc(n, true)));
                out["oldGc"] = json!(avg(&|n| is_gc(n, false)));
                rows.push((qps, out));
            }
        }
        "jar" => {
            let keyword = q.keyword.as_deref().unwrap_or_default().to_lowercase();
            for (domain, s) in q.each(&app, ReportKind::Heartbeat).await? {
                let mut jars: BTreeMap<(String, String), BTreeSet<String>> = BTreeMap::new();
                for h in s.heartbeats.values() {
                    for jar in heartbeat_jars(&h.data).into_iter().filter(|(n, _)| n.to_lowercase().contains(&keyword)) {
                        jars.entry(jar).or_default().insert(h.ip.clone());
                    }
                }
                rows.extend(jars.into_iter().map(|((jar, version), ips)| (0.0, json!({ "domain": domain, "jar": jar, "version": version, "ips": ips }))));
            }
        }
        "alert" => {
            // 按应用汇总告警次数，查询的是所选范围内的记录。
            let (a, b) = crate::alert::bounds(&app, from, to);
            let mut summary: BTreeMap<(String, String, String), [u64; 2]> = BTreeMap::new();
            for r in crate::alert::records(&app.db, a, b, "").await.map_err(db)?.into_iter().filter(|r| r.level != "recovered") {
                summary.entry((r.domain, r.rule_name, r.source)).or_default()[usize::from(r.level == "error")] += 1;
            }
            rows.extend(
                summary.into_iter().map(|((d, rule, source), [w, e])| {
                    ((w + e) as f64, json!({ "domain": d, "rule": rule, "source": source, "warning": w, "error": e, "count": w + e }))
                }),
            );
        }
        // 全站汇总：把各应用中配置的类型合在一起。给出 keyword 时列出该类型下各应用的贡献。
        "all" | "allEvent" => {
            let (report, name) = if kind == "all" { (ReportKind::Transaction, "transaction") } else { (ReportKind::Event, "event") };
            let ops = app.ops();
            let rules: Vec<_> = ops.all_report.iter().filter(|r| r.report == name).collect();
            let only = q.keyword.as_deref().unwrap_or_default();
            let mut merged: BTreeMap<(String, String), (NamedStat, BTreeSet<String>)> = BTreeMap::new();
            for (domain, s) in q.each(&app, report).await? {
                let map = if report == ReportKind::Transaction { &s.transactions } else { &s.events };
                for r in rules.iter().filter(|r| only.is_empty() || r.kind == only) {
                    for (n, stat) in map.get(&r.kind).into_iter().flatten().filter(|(n, _)| crate::ops::hit(&r.name, n)) {
                        let key = if only.is_empty() { n.clone() } else { domain.clone() };
                        let e = merged.entry((r.kind.clone(), key)).or_default();
                        e.0.merge(stat);
                        e.1.insert(domain.clone());
                    }
                }
            }
            rows.extend(merged.iter().map(|((t, n), (s, d))| (s.count as f64, row(json!({ "type": t, "name": n, "domains": d.len() }), s))));
        }
        _ => return Err(ApiError::bad_request("type 只能是 service、client、heavy、utilization、jar、alert、all、allEvent")),
    }
    rows.sort_by(|a, b| b.0.total_cmp(&a.0));
    success(json!({ "period": period_text(from, app.settings.timezone), "items": rows.into_iter().take(500).map(|(_, v)| v).collect::<Vec<_>>() }))
}

pub async fn overload(State(app): State<AppState>, query: ScopeQuery) -> ApiResult<Value> {
    let Query(q) = query?;
    let (_, from, to) = q.range(&app)?;
    let rows = app.db.capacity(from, to, q.domain()).await.map_err(db)?;
    let items: Vec<Value> = rows
        .into_iter()
        .map(|(p, span, name, domain, node, size)| json!({ "period": p.format("%Y-%m-%dT%H:%M").to_string(), "span": span, "name": name, "domain": domain, "node": node, "bytes": size }))
        .collect();
    success(json!({ "period": period_text(from, app.settings.timezone), "items": items }))
}
