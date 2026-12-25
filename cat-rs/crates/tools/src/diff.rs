use std::collections::hash_map::RandomState;
use std::collections::{BTreeMap, BTreeSet};
use std::hash::BuildHasher;

use anyhow::ensure;
use cat_protocol::normalize_url;
use serde::Deserialize;
use serde_json::Value;

use crate::http::Backend;

#[derive(clap::Args)]
pub struct Args {
    /// Java 版，必须包含 PR #12，例如 http://127.0.0.1:8080
    #[arg(long)]
    old: Backend,
    /// Rust 版，例如 http://127.0.0.1:8090
    #[arg(long)]
    new: Backend,
    /// 已经结束的小时，例如 2026-12-25T10:00
    #[arg(long)]
    period: String,
}

const LOGVIEWS: usize = 100;

#[derive(Deserialize)]
struct Overview {
    period: String,
    #[serde(default)]
    domains: BTreeSet<String>,
    lost: u64,
}

#[derive(Deserialize)]
struct Report<T> {
    items: Vec<T>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct NamedItem {
    #[serde(rename = "type")]
    kind: String,
    name: String,
    count: u64,
    fail_count: u64,
    min: u64,
    max: u64,
    avg: f64,
    sum: u64,
    #[serde(default)]
    sample_message_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProblemItem {
    status: String,
    #[serde(rename = "type")]
    kind: String,
    name: String,
    count: u64,
    message_ids: Vec<String>,
}

#[derive(Deserialize)]
struct HeartbeatItem {
    ip: Option<String>,
}

#[derive(Deserialize)]
struct MetricItem {
    name: String,
    tags: String,
    kind: String,
    count: u64,
    sum: f64,
}

#[derive(Debug, Clone, Default, PartialEq)]
struct Stat {
    count: u64,
    fail: u64,
    min: u64,
    max: u64,
    avg: f64,
    sum: u64,
    /// 由几个名称合并而来。
    parts: u64,
}

type Named = BTreeMap<(String, String), Stat>;

/// 一个应用一小时的报表，名称已按 Rust 版的规则归一化。
#[derive(Debug, Clone, Default)]
struct App {
    transactions: Named,
    events: Named,
    problems: BTreeMap<(String, String, String), u64>,
    heartbeats: BTreeSet<String>,
    metrics: BTreeMap<(String, String), (String, u64, f64)>,
    message_ids: BTreeSet<String>,
}

const OTHERS: &str = "OTHERS";
const TRUNCATED: &str = "截断事务，Java 每段都算一次";
const CAPPED: &str = "超出名称上限，Rust 归入 OTHERS";
const LOST: &str = "Rust 计入 lost 的帧，Java 照收";

/// 方案 9.2 允许的差异按原因分组，其余都是意外差异。
#[derive(Debug, Default)]
struct Findings {
    unexpected: Vec<String>,
    allowed: BTreeMap<&'static str, Vec<String>>,
}

impl Findings {
    fn report<T: PartialEq + std::fmt::Display>(&mut self, place: &str, java: T, rust: T, reason: Option<&'static str>) {
        if java != rust {
            let line = format!("{place}：Java {java}，Rust {rust}");
            match reason {
                Some(reason) => self.allowed.entry(reason).or_default().push(line),
                None => self.unexpected.push(line),
            }
        }
    }
}

pub fn run(args: &Args) -> anyhow::Result<()> {
    let period = [("period", args.period.as_str())];
    let (java, rust) = (args.old.get::<Overview>("/api/overview", &period)?, args.new.get::<Overview>("/api/overview", &period)?);
    ensure!(java.period == rust.period, "两个后端解析出的小时不同: {} 和 {}，请检查时区", java.period, rust.period);
    for backend in [&args.old, &args.new] {
        ensure!(backend.get::<Overview>("/api/overview", &[])?.period != java.period, "{} 还没有结束，只能对比已结束的小时", java.period);
    }
    let mut found = Findings::default();
    for domain in java.domains.symmetric_difference(&rust.domains) {
        found.unexpected.push(format!("应用 {domain} 只在 {} 版出现", if java.domains.contains(domain) { "Java" } else { "Rust" }));
    }
    let mut message_ids = BTreeSet::new();
    for domain in java.domains.intersection(&rust.domains) {
        let (java_app, rust_app) = (App::load(&args.old, domain, &args.period)?, App::load(&args.new, domain, &args.period)?);
        java_app.compare(&rust_app, domain, &mut found);
        message_ids.extend(java_app.message_ids);
        message_ids.extend(rust_app.message_ids);
    }
    let compared = compare_logviews(args, message_ids, &mut found)?;
    found.report("启动以来丢失的帧", java.lost, rust.lost, (rust.lost > java.lost).then_some(LOST));
    for (reason, lines) in &found.allowed {
        println!("允许的差异（{reason}），共 {} 处，请抽样核对：", lines.len());
        for line in lines {
            println!("  {line}");
        }
    }
    println!("意外差异，共 {} 处", found.unexpected.len());
    for line in &found.unexpected {
        println!("  {line}");
    }
    if rust.lost > java.lost && !found.unexpected.is_empty() {
        println!("Rust 比 Java 多丢 {} 帧，报表的意外差异可能由此产生，请用录制文件核对", rust.lost - java.lost);
    }
    println!("小时 {}  应用 {}  Logview {compared}", java.period, java.domains.len());
    ensure!(found.unexpected.is_empty(), "有允许范围之外的差异");
    Ok(())
}

fn clip(text: &str) -> String {
    text.chars().take(256).collect()
}

fn url_name(name: &str) -> String {
    normalize_url(&clip(name)).into_owned()
}

fn from_transaction(status: &str) -> bool {
    matches!(status, "failure" | "long")
}

impl App {
    fn load(backend: &Backend, domain: &str, period: &str) -> anyhow::Result<Self> {
        let query = [("domain", domain), ("period", period)];
        let mut app = Self::default();
        for item in backend.get::<Report<NamedItem>>("/api/reports/transaction", &query)?.items {
            app.add_transaction(item);
        }
        for item in backend.get::<Report<NamedItem>>("/api/reports/event", &query)?.items {
            app.add_event(item);
        }
        for item in backend.get::<Report<ProblemItem>>("/api/reports/problem", &query)?.items {
            app.add_problem(item);
        }
        let heartbeats = backend.get::<Report<HeartbeatItem>>("/api/reports/heartbeat", &query)?.items;
        app.heartbeats = heartbeats.into_iter().map(|h| h.ip.filter(|ip| !ip.is_empty()).unwrap_or_else(|| "unknown".into())).collect();
        let metrics = backend.get::<Report<MetricItem>>("/api/reports/business", &query)?.items;
        app.metrics = metrics.into_iter().map(|m| ((m.name, m.tags), (m.kind, m.count, m.sum))).collect();
        Ok(app)
    }

    fn add_transaction(&mut self, item: NamedItem) {
        let name = if item.kind == "URL" { url_name(&item.name) } else { clip(&item.name) };
        self.message_ids.extend(add_named(&mut self.transactions, item, name));
    }

    fn add_event(&mut self, item: NamedItem) {
        let name = clip(&item.name);
        self.message_ids.extend(add_named(&mut self.events, item, name));
    }

    fn add_problem(&mut self, item: ProblemItem) {
        // 只有事务产生的问题用归一化的名称，Event 产生的问题 status 等于 type。
        let name = if from_transaction(&item.status) && item.kind == "URL" { url_name(&item.name) } else { clip(&item.name) };
        *self.problems.entry((clip(&item.status), clip(&item.kind), name)).or_default() += item.count;
        self.message_ids.extend(item.message_ids);
    }

    /// `self` 是 Java 版。
    fn compare(&self, rust: &Self, domain: &str, found: &mut Findings) {
        let event_count = |kind: &str, name: &str| self.events.get(&(kind.into(), name.into())).map_or(0, |s| s.count);
        let truncation = Truncation { segments: event_count("RemoteCall", "Next"), totals: event_count("TruncatedTransaction", "TotalDuration") };
        compare_named(&format!("{domain} transaction"), &self.transactions, &rust.transactions, &truncation, found);
        compare_named(&format!("{domain} event"), &self.events, &rust.events, &Truncation::default(), found);
        compare_problems(&format!("{domain} problem"), &self.problems, &rust.problems, &truncation, found);
        found.report(&format!("{domain} heartbeat IP"), format!("{:?}", self.heartbeats), format!("{:?}", rust.heartbeats), None);
        for key in keys(&self.metrics, &rust.metrics) {
            let text = |app: &Self| app.metrics.get(key).map_or("没有".into(), |(kind, count, sum)| format!("{kind} 次数 {count} 总和 {sum}"));
            found.report(&format!("{domain} business {} {}", key.0, key.1), text(self), text(rust), None);
        }
    }
}

/// 返回样本 messageId。
fn add_named(stats: &mut Named, item: NamedItem, name: String) -> Option<String> {
    let stat = stats.entry((clip(&item.kind), name)).or_default();
    if stat.parts == 0 {
        *stat = Stat { count: item.count, fail: item.fail_count, min: item.min, max: item.max, avg: item.avg, sum: item.sum, parts: 1 };
    } else {
        stat.count += item.count;
        stat.fail += item.fail_count;
        (stat.min, stat.max) = (stat.min.min(item.min), stat.max.max(item.max));
        stat.sum += item.sum;
        stat.avg = stat.sum as f64 / stat.count as f64;
        stat.parts += 1;
    }
    item.sample_message_id.filter(|id| !id.is_empty())
}

fn keys<'a, K: Ord, V>(java: &'a BTreeMap<K, V>, rust: &'a BTreeMap<K, V>) -> BTreeSet<&'a K> {
    java.keys().chain(rust.keys()).collect()
}

/// 该小时里截断事务的线索。`segments` 是被截断的段数，`totals` 是带总耗时的最后一段数。
#[derive(Default)]
struct Truncation {
    segments: u64,
    totals: u64,
}

impl Truncation {
    /// Java 最多多出 `segments` 次根事务。
    fn explains(&self, java: u64, rust: u64) -> Option<&'static str> {
        (java > rust && java - rust <= self.segments).then_some(TRUNCATED)
    }
}

fn compare_named(place: &str, java: &Named, rust: &Named, truncation: &Truncation, found: &mut Findings) {
    let empty = Stat::default();
    let rust_types: BTreeSet<&str> = rust.keys().map(|(kind, _)| kind.as_str()).collect();
    // 类型超限时整个类型归入 OTHERS，名称超限时归入该类型的 OTHERS。两种都只能按类型比较总数。
    let group = |kind: &str| {
        if rust_types.contains(OTHERS) && !rust_types.contains(kind) {
            Some(OTHERS.to_owned())
        } else {
            (kind == OTHERS || rust.contains_key(&(kind.to_owned(), OTHERS.to_owned()))).then(|| kind.to_owned())
        }
    };
    let mut groups: BTreeMap<String, (u64, u64, u64, u64)> = BTreeMap::new();
    for key in keys(java, rust) {
        let (a, b) = (java.get(key).unwrap_or(&empty), rust.get(key).unwrap_or(&empty));
        if let Some(kind) = group(&key.0) {
            let total = groups.entry(kind).or_default();
            *total = (total.0 + a.count, total.1 + b.count, total.2 + a.fail, total.3 + b.fail);
            continue;
        }
        let place = format!("{place} {}/{}", key.0, key.1);
        found.report(&format!("{place} 次数"), a.count, b.count, truncation.explains(a.count, b.count));
        found.report(&format!("{place} 失败"), a.fail, b.fail, truncation.explains(a.fail, b.fail));
        if a.count == 0 || b.count == 0 {
            continue;
        }
        // 根事务被排除，或耗时换成了总耗时。
        let reason = truncation.explains(a.count, b.count).or((truncation.totals > 0).then_some(TRUNCATED));
        found.report(&format!("{place} 最小"), a.min, b.min, reason);
        found.report(&format!("{place} 最大"), a.max, b.max, reason);
        // Java 合并前的每个名称都各自舍去了不足 1 毫秒的部分。
        if !(a.sum..a.sum + a.parts).contains(&b.sum) {
            found.report(&format!("{place} 总耗时"), a.sum, b.sum, reason);
        }
        // Rust 保留两位小数，1.999 会变成 2.00，所以这里允许等于 1。
        if a.count == b.count && (b.avg - a.avg).abs() > 1.001 {
            found.report(&format!("{place} 平均"), a.avg, b.avg, reason);
        }
    }
    for (kind, (java_count, rust_count, java_fail, rust_fail)) in groups {
        let place = format!("{place} {kind} 按类型汇总");
        for (field, a, b) in [("次数", java_count, rust_count), ("失败", java_fail, rust_fail)] {
            found.report(&format!("{place}{field}"), a, b, truncation.explains(a, b));
        }
        if java_count == rust_count && java_fail == rust_fail {
            found.allowed.entry(CAPPED).or_default().push(format!("{place}相等，共 {java_count} 次"));
        }
    }
}

fn compare_problems(
    place: &str,
    java: &BTreeMap<(String, String, String), u64>,
    rust: &BTreeMap<(String, String, String), u64>,
    truncation: &Truncation,
    found: &mut Findings,
) {
    let capped = rust.keys().any(|(status, ..)| status == OTHERS);
    if capped {
        let (a, b) = (java.values().sum::<u64>(), rust.values().sum::<u64>());
        found.report(&format!("{place} 总次数"), a, b, truncation.explains(a, b));
        if a == b {
            found.allowed.entry(CAPPED).or_default().push(format!("{place} 总次数相等，共 {a} 次"));
        }
        return;
    }
    for key in keys(java, rust) {
        let (a, b) = (java.get(key).copied().unwrap_or(0), rust.get(key).copied().unwrap_or(0));
        let mut reason = from_transaction(&key.0).then(|| truncation.explains(a, b)).flatten();
        // 换成总耗时后，根事务可能从正常变成长事务。
        if key.0 == "long" && b > a && b - a <= truncation.totals {
            reason = Some(TRUNCATED);
        }
        found.report(&format!("{place} {} {}/{}", key.0, key.1, key.2), a, b, reason);
    }
}

/// 从报表引用的 messageId 里随机抽查，返回实际比较的条数。
fn compare_logviews(args: &Args, message_ids: BTreeSet<String>, found: &mut Findings) -> anyhow::Result<usize> {
    let random = RandomState::new();
    let mut ids: Vec<_> = message_ids.into_iter().collect();
    ids.sort_by_cached_key(|id| random.hash_one(id));
    let mut compared = 0;
    for id in ids {
        if compared == LOGVIEWS {
            break;
        }
        let query = [("messageId", id.as_str())];
        let difference = match (args.old.find::<Value>("/api/logview", &query)?, args.new.find::<Value>("/api/logview", &query)?) {
            // 两边都过期了，换下一条。
            (None, None) => continue,
            (Some(_), None) => Some("在 Rust 版找不到".into()),
            (None, Some(_)) => Some("在 Java 版找不到".into()),
            (Some(java), Some(rust)) => tree_difference(&java["message"], &rust["message"]).map(|path| format!("的 {path} 不同")),
        };
        compared += 1;
        found.unexpected.extend(difference.map(|d| format!("Logview {id} {d}")));
    }
    Ok(compared)
}

/// 返回第一处不同的位置。JSON 解析器限制了嵌套层数，所以可以递归。
fn tree_difference(java: &Value, rust: &Value) -> Option<String> {
    // Java 省略值为 null 的字段。
    fn text(value: &Value) -> &str {
        value.as_str().unwrap_or_default()
    }
    if java.is_null() != rust.is_null() {
        return Some("message".into());
    }
    if let Some(field) = ["kind", "type", "name", "status", "data"].into_iter().find(|f| text(&java[f]) != text(&rust[f])) {
        return Some(field.into());
    }
    if let Some(field) = ["timestamp", "durationMicros"].into_iter().find(|f| java[f] != rust[f]) {
        return Some(field.into());
    }
    let children = |v: &Value| v["children"].as_array().cloned().unwrap_or_default();
    let (java, rust) = (children(java), children(rust));
    if java.len() != rust.len() {
        return Some("children 数量".into());
    }
    java.iter().zip(&rust).enumerate().find_map(|(i, (a, b))| Some(format!("children[{i}].{}", tree_difference(a, b)?)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn item(kind: &str, name: &str, count: u64, sum: u64) -> NamedItem {
        let avg = sum.checked_div(count).unwrap_or(0) as f64;
        NamedItem { kind: kind.into(), name: name.into(), count, fail_count: 0, min: 1, max: 9, avg, sum, sample_message_id: None }
    }

    fn app(transactions: &[(&str, &str, u64, u64)], events: &[(&str, &str, u64)]) -> App {
        let mut app = App::default();
        for (kind, name, count, sum) in transactions {
            app.add_transaction(item(kind, name, *count, *sum));
        }
        for (kind, name, count) in events {
            app.add_event(item(kind, name, *count, 0));
        }
        app
    }

    /// 返回意外差异数和允许的差异数。
    fn compare(java: &App, rust: &App) -> (usize, usize) {
        let mut found = Findings::default();
        java.compare(rust, "app", &mut found);
        (found.unexpected.len(), found.allowed.values().map(Vec::len).sum())
    }

    #[test]
    fn reports_must_be_equal() {
        let java = app(&[("SQL", "a", 10, 50)], &[("E", "e", 3)]);
        assert_eq!(compare(&java, &java), (0, 0));
        assert_eq!(compare(&java, &app(&[("SQL", "a", 10, 51)], &[("E", "e", 3)])), (1, 0));
        assert_eq!(compare(&java, &app(&[("SQL", "a", 11, 50)], &[("E", "e", 3)])), (1, 0));
        assert_eq!(compare(&java, &app(&[("SQL", "a", 10, 50)], &[("E", "e", 2)])), (1, 0));
        assert_eq!(compare(&java, &app(&[], &[("E", "e", 3)])), (1, 0));
        assert_eq!(compare(&app(&[], &[("E", "e", 3)]), &java), (1, 0));
    }

    #[test]
    fn batched_apps_must_be_equal_too() {
        let java = app(&[("System", "EventAggregator", 1, 0)], &[("Biz", "x", 57)]);
        assert_eq!(compare(&java, &java), (0, 0));
        assert_eq!(compare(&java, &app(&[("System", "EventAggregator", 1, 0)], &[("Biz", "x", 58)])), (1, 0));
    }

    #[test]
    fn average_may_differ_by_less_than_a_millisecond() {
        let java = app(&[("SQL", "a", 10, 59)], &[]);
        let mut rust = java.clone();
        let mut average = |value| {
            rust.transactions.values_mut().next().unwrap().avg = value;
            compare(&java, &rust)
        };
        assert_eq!(average(5.95), (0, 0));
        assert_eq!(average(6.0), (0, 0));
        assert_eq!(average(6.01), (1, 0));
    }

    #[test]
    fn java_url_names_are_normalized_and_merged() {
        let java = app(&[("URL", "/o/1", 2, 4), ("URL", "/o/2", 3, 6)], &[]);
        assert_eq!(compare(&java, &app(&[("URL", "/o/{num}", 5, 10)], &[])), (0, 0));
        // 两个名称各舍去不足 1 毫秒，合计最多差 1。
        assert_eq!(compare(&java, &app(&[("URL", "/o/{num}", 5, 11)], &[])), (0, 0));
        assert_eq!(compare(&java, &app(&[("URL", "/o/{num}", 5, 12)], &[])), (1, 0));
    }

    #[test]
    fn truncated_transactions_lose_at_most_one_count_per_segment() {
        let rust = |next| app(&[("Task", "big", 1, 30)], &[("RemoteCall", "Next", next)]);
        assert_eq!(compare(&app(&[("Task", "big", 3, 30)], &[("RemoteCall", "Next", 2)]), &rust(2)), (0, 1));
        assert_eq!(compare(&app(&[("Task", "big", 3, 30)], &[("RemoteCall", "Next", 1)]), &rust(1)), (1, 0));
        // Rust 更多不能用截断解释。
        assert_eq!(compare(&rust(2), &app(&[("Task", "big", 3, 30)], &[("RemoteCall", "Next", 2)])), (1, 0));
        // 最后一段换成总耗时，次数不变。
        let total = |sum| app(&[("Task", "big", 1, sum)], &[("TruncatedTransaction", "TotalDuration", 1)]);
        assert_eq!(compare(&total(10), &total(500)), (0, 2));
    }

    #[test]
    fn capped_names_are_compared_per_type() {
        let java = app(&[("SQL", "a", 1, 1), ("SQL", "b", 2, 2), ("SQL", "c", 3, 3), ("T1", "x", 4, 4), ("T2", "x", 5, 5), ("Z", "z", 1, 1)], &[]);
        let rust = app(&[("SQL", "a", 1, 1), ("SQL", "OTHERS", 5, 5), ("OTHERS", "x", 9, 9), ("Z", "z", 1, 1)], &[]);
        assert_eq!(compare(&java, &rust), (0, 2));
        let short = app(&[("SQL", "a", 1, 1), ("SQL", "OTHERS", 4, 4), ("OTHERS", "x", 9, 9), ("Z", "z", 2, 1)], &[]);
        assert_eq!(compare(&java, &short), (2, 1));
    }

    #[test]
    fn problems() {
        let problem = |status: &str, name: &str, count| ProblemItem { status: status.into(), kind: "URL".into(), name: name.into(), count, message_ids: vec![] };
        let app = |problems: Vec<ProblemItem>| {
            let mut app = App::default();
            for p in problems {
                app.add_problem(p);
            }
            app
        };
        let java = app(vec![problem("failure", "/a/1", 1), problem("failure", "/a/2", 1), problem("URL", "/a/1", 1)]);
        assert_eq!(compare(&java, &app(vec![problem("failure", "/a/{num}", 2), problem("URL", "/a/1", 1)])), (0, 0));
        assert_eq!(compare(&java, &app(vec![])), (2, 0));
        let capped = |count| app(vec![problem("failure", "/a/{num}", 2), problem("OTHERS", "OTHERS", count)]);
        assert_eq!(compare(&java, &capped(1)), (0, 1));
        assert_eq!(compare(&java, &capped(2)), (1, 0));
    }

    #[test]
    fn heartbeats_and_metrics() {
        let mut java = App::default();
        java.heartbeats.insert("10.0.0.1".into());
        java.metrics.insert(("m".into(), "city=台北".into()), ("duration".into(), 2, 50.0));
        assert_eq!(compare(&java, &java.clone()), (0, 0));
        let mut rust = java.clone();
        rust.heartbeats.clear();
        rust.metrics.values_mut().next().unwrap().2 = 51.0;
        assert_eq!(compare(&java, &rust), (2, 0));
        rust.metrics.clear();
        assert_eq!(compare(&java, &rust), (2, 0));
    }

    #[test]
    fn logview_trees() {
        let leaf = |data: Value| json!({"kind": "event", "type": "E", "name": "e", "status": "0", "data": data, "timestamp": 1, "durationMicros": 0, "children": []});
        let tree =
            |child: Value| json!({"kind": "transaction", "type": "T", "name": "t", "status": "0", "data": "", "timestamp": 1, "durationMicros": 5, "children": [child]});
        assert_eq!(tree_difference(&tree(leaf(json!(null))), &tree(leaf(json!("")))), None);
        assert_eq!(tree_difference(&tree(leaf(json!("a"))), &tree(leaf(json!("b")))).as_deref(), Some("children[0].data"));
        assert_eq!(tree_difference(&json!(null), &tree(leaf(json!("")))).as_deref(), Some("message"));
    }

    fn backend(domains: &'static [&'static str], count: u64, lost: u64, data: Option<&'static str>) -> Backend {
        crate::http::tests::serve(move |path| {
            let data = match path.split('?').next().unwrap() {
                "/api/overview" => {
                    json!({"period": if path.contains("period=") { "2026-12-25T10:00" } else { "2026-12-25T11:00" }, "domains": domains, "received": 1, "lost": lost})
                }
                "/api/reports/transaction" => {
                    json!({"items": [{"type": "SQL", "name": "a", "count": count, "failCount": 0, "failPercent": 0, "min": 1, "max": 1, "avg": 1, "sum": count, "sampleMessageId": "app-1-1-1"}]})
                }
                "/api/logview" => match data {
                    Some(data) => {
                        json!({"message": {"kind": "transaction", "type": "SQL", "name": "a", "status": "0", "data": data, "timestamp": 1, "durationMicros": 1000, "children": []}})
                    }
                    None => return json!({"code": 1, "message": "Logview not found"}).to_string(),
                },
                _ => json!({"items": []}),
            };
            json!({"code": 0, "message": "ok", "data": data}).to_string()
        })
    }

    #[test]
    fn exit_status_follows_unexpected_differences() {
        let passes = |old, new, period: &str| run(&Args { old, new, period: period.into() }).is_ok();
        let java = || backend(&["app"], 3, 1, Some("x"));
        assert!(passes(java(), java(), "2026-12-25T10:00"));
        assert!(passes(java(), backend(&["app"], 3, 2, Some("x")), "2026-12-25T10:00"));
        for rust in [
            backend(&["app"], 3, 0, Some("x")),
            backend(&["app"], 4, 1, Some("x")),
            backend(&["app"], 3, 1, Some("y")),
            backend(&["app"], 3, 1, None),
            backend(&["App", "app"], 3, 1, Some("x")),
        ] {
            assert!(!passes(java(), rust, "2026-12-25T10:00"));
        }
    }
}
