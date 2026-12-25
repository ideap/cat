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
    /// 旧后端，例如 http://127.0.0.1:8080
    #[arg(long)]
    old: Backend,
    /// 新后端，例如 http://127.0.0.1:8090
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

#[derive(Debug, Clone, Default, PartialEq)]
struct Stat {
    count: u64,
    fail: u64,
    min: u64,
    max: u64,
    avg: f64,
    sum: u64,
}

type Named = BTreeMap<(String, String), Stat>;

/// 一个应用一小时的报表，名称已按新版规则归一化。
#[derive(Debug, Clone, Default)]
struct App {
    transactions: Named,
    events: Named,
    problems: BTreeMap<(String, String, String), u64>,
    heartbeats: BTreeSet<String>,
    message_ids: BTreeSet<String>,
}

#[derive(Debug, Default)]
struct Findings {
    unexpected: Vec<String>,
    expected: Vec<String>,
}

pub fn run(args: &Args) -> anyhow::Result<()> {
    let period = [("period", args.period.as_str())];
    let (old, new) = (args.old.get::<Overview>("/api/overview", &period)?, args.new.get::<Overview>("/api/overview", &period)?);
    ensure!(old.period == new.period, "两个后端解析出的小时不同: {} 和 {}，请检查时区", old.period, new.period);
    for backend in [&args.old, &args.new] {
        ensure!(backend.get::<Overview>("/api/overview", &[])?.period != old.period, "{} 还没有结束，只能对比已结束的小时", old.period);
    }
    let mut found = Findings::default();
    compare_domains(&old.domains, &new.domains, &mut found);
    let mut message_ids = BTreeSet::new();
    for domain in old.domains.intersection(&new.domains) {
        let old_app = App::load(&args.old, domain, &args.period)?;
        let new_app = App::load(&args.new, domain, &args.period)?;
        let mut app = Findings::default();
        old_app.compare(&new_app, domain, &mut app);
        if has_case_variant(domain, &new.domains) {
            found.expected.append(&mut app.unexpected);
        }
        found.unexpected.append(&mut app.unexpected);
        found.expected.append(&mut app.expected);
        message_ids.extend(old_app.message_ids);
    }
    let compared = compare_logviews(args, message_ids, &mut found)?;
    for line in &found.expected {
        println!("预期差异  {line}");
    }
    for line in &found.unexpected {
        println!("意外差异  {line}");
    }
    println!("启动以来丢失的帧：旧 {}，新 {}。旧版不能解码 PT1，会计入丢失", old.lost, new.lost);
    println!("小时 {}  应用 {}  Logview {compared}  预期差异 {}  意外差异 {}", old.period, old.domains.len(), found.expected.len(), found.unexpected.len());
    ensure!(found.unexpected.is_empty(), "有预期之外的差异");
    Ok(())
}

/// 旧版库里的应用名不区分大小写，只差大小写的应用会互相覆盖。
fn has_case_variant(domain: &str, domains: &BTreeSet<String>) -> bool {
    domains.iter().any(|d| d != domain && d.to_lowercase() == domain.to_lowercase())
}

fn compare_domains(old: &BTreeSet<String>, new: &BTreeSet<String>, found: &mut Findings) {
    for domain in old.difference(new) {
        found.unexpected.push(format!("应用 {domain} 只在旧版出现"));
    }
    for domain in new.difference(old) {
        let reason = if has_case_variant(domain, new) { "，因为旧版不区分大小写" } else { "" };
        found.expected.push(format!("应用 {domain} 只在新版出现{reason}"));
    }
}

fn clip(text: &str) -> String {
    text.chars().take(256).collect()
}

fn url_name(name: &str) -> String {
    normalize_url(&clip(name)).into_owned()
}

impl App {
    fn load(backend: &Backend, domain: &str, period: &str) -> anyhow::Result<Self> {
        let query = [("domain", domain), ("period", period)];
        let mut app = Self::default();
        for item in backend.get::<Report<NamedItem>>("/api/reports/transaction", &query)?.items {
            app.add_transaction(item);
        }
        for item in backend.get::<Report<NamedItem>>("/api/reports/event", &query)?.items {
            let name = clip(&item.name);
            app.add_named(false, item, name);
        }
        for item in backend.get::<Report<ProblemItem>>("/api/reports/problem", &query)?.items {
            app.add_problem(item);
        }
        app.heartbeats = backend
            .get::<Report<HeartbeatItem>>("/api/reports/heartbeat", &query)?
            .items
            .into_iter()
            .map(|h| h.ip.filter(|ip| !ip.is_empty()).unwrap_or_else(|| "unknown".into()))
            .collect();
        Ok(app)
    }

    fn add_transaction(&mut self, item: NamedItem) {
        let name = if item.kind == "URL" { url_name(&item.name) } else { clip(&item.name) };
        self.add_named(true, item, name);
    }

    fn add_named(&mut self, transaction: bool, item: NamedItem, name: String) {
        self.message_ids.extend(item.sample_message_id.filter(|id| !id.is_empty()));
        let stats = if transaction { &mut self.transactions } else { &mut self.events };
        let stat = stats.entry((clip(&item.kind), name)).or_default();
        if stat.count == 0 {
            *stat = Stat { count: item.count, fail: item.fail_count, min: item.min, max: item.max, avg: item.avg, sum: item.sum };
            return;
        }
        stat.count += item.count;
        stat.fail += item.fail_count;
        (stat.min, stat.max) = (stat.min.min(item.min), stat.max.max(item.max));
        stat.sum += item.sum;
        stat.avg = stat.sum as f64 / stat.count as f64;
    }

    fn add_problem(&mut self, item: ProblemItem) {
        // 只有事务产生的问题用归一化的名称，Event 产生的问题 status 等于 type。
        let from_transaction = matches!(item.status.as_str(), "failure" | "long");
        let name = if from_transaction && item.kind == "URL" { url_name(&item.name) } else { clip(&item.name) };
        *self.problems.entry((clip(&item.status), clip(&item.kind), name)).or_default() += item.count;
        self.message_ids.extend(item.message_ids);
    }

    fn event_count(&self, kind: &str, name: &str) -> u64 {
        self.events.get(&(kind.into(), name.into())).map_or(0, |s| s.count)
    }

    fn has_batches(&self) -> bool {
        ["TransactionAggregator", "EventAggregator"].iter().any(|name| self.transactions.contains_key(&("System".into(), (*name).into())))
    }

    /// `self` 是旧版。
    fn compare(&self, new: &Self, domain: &str, found: &mut Findings) {
        let batches = self.has_batches() || new.has_batches();
        // 旧版把截断的每一段都算一次执行，新版只算一次。
        let extra_segments = self.event_count("RemoteCall", "Next");
        let truncated = extra_segments > 0 || self.event_count("TruncatedTransaction", "TotalDuration") > 0;
        let rules = Rules { batches, extra_segments };
        let capped = new.transactions.keys().chain(new.events.keys()).any(|(t, n)| t == "OTHERS" || n == "OTHERS");
        let empty = Stat::default();

        for (label, old_stats, new_stats, transaction) in [("transaction", &self.transactions, &new.transactions, true), ("event", &self.events, &new.events, false)] {
            for key in old_stats.keys().chain(new_stats.keys()).collect::<BTreeSet<_>>() {
                let (a, b) = (old_stats.get(key).unwrap_or(&empty), new_stats.get(key).unwrap_or(&empty));
                let place = format!("{domain} {label} {}/{}", key.0, key.1);
                let overflow = capped && (key.0 == "OTHERS" || key.1 == "OTHERS" || b.count == 0);
                for (field, x, y) in [("次数", a.count, b.count), ("失败", a.fail, b.fail)] {
                    found.report(&format!("{place} {field}"), x, y, overflow || rules.allows(x, y, transaction));
                }
                if !transaction || batches || a.count == 0 || b.count == 0 {
                    continue;
                }
                found.report(&format!("{place} 最小"), a.min, b.min, truncated);
                found.report(&format!("{place} 最大"), a.max, b.max, truncated);
                if a.count == b.count {
                    if b.sum < a.sum || b.sum - a.sum > a.count {
                        found.report(&format!("{place} 总耗时"), a.sum, b.sum, truncated);
                    }
                    // 旧版的平均值舍去了小数，所以用总耗时重算。0.01 是新版保留两位小数的误差。
                    let average = a.sum as f64 / a.count as f64;
                    if (b.avg - average).abs() > 1.01 {
                        found.report(&format!("{place} 平均"), format!("{average:.2}"), b.avg.to_string(), truncated);
                    }
                }
            }
        }
        let capped = new.problems.keys().any(|(status, ..)| status == "OTHERS");
        for key in self.problems.keys().chain(new.problems.keys()).collect::<BTreeSet<_>>() {
            let (a, b) = (self.problems.get(key).copied().unwrap_or(0), new.problems.get(key).copied().unwrap_or(0));
            let from_transaction = matches!(key.0.as_str(), "failure" | "long");
            let overflow = capped && (key.0 == "OTHERS" || b == 0);
            // 截断事务改用总耗时后，可能新增一条长事务。
            let allowed = overflow || (truncated && key.0 == "long") || rules.allows(a, b, from_transaction);
            found.report(&format!("{domain} problem {} {}/{}", key.0, key.1, key.2), a, b, allowed);
        }
        if self.heartbeats != new.heartbeats {
            found.unexpected.push(format!("{domain} heartbeat IP：旧 {:?}，新 {:?}", self.heartbeats, new.heartbeats));
        }
    }
}

struct Rules {
    batches: bool,
    extra_segments: u64,
}

impl Rules {
    fn allows(&self, old: u64, new: u64, transaction: bool) -> bool {
        if new >= old { self.batches } else { transaction && old - new <= self.extra_segments }
    }
}

impl Findings {
    fn report<T: PartialEq + std::fmt::Display>(&mut self, place: &str, old: T, new: T, allowed: bool) {
        if old != new {
            let list = if allowed { &mut self.expected } else { &mut self.unexpected };
            list.push(format!("{place}：旧 {old}，新 {new}"));
        }
    }
}

/// 从旧报表引用的 messageId 里随机抽查，返回实际比较的条数。
fn compare_logviews(args: &Args, message_ids: BTreeSet<String>, found: &mut Findings) -> anyhow::Result<usize> {
    let random = RandomState::new();
    let mut ids: Vec<_> = message_ids.into_iter().collect();
    ids.sort_by_cached_key(|id| random.hash_one(id));
    let mut compared = 0;
    for id in ids {
        if compared == LOGVIEWS {
            break;
        }
        // 旧版自己也查不到的（跨小时的长事务、已过期）无从比较，换下一条。
        let query = [("messageId", id.as_str())];
        let Some(old) = args.old.find::<Value>("/api/logview", &query)? else { continue };
        compared += 1;
        match args.new.find::<Value>("/api/logview", &query)? {
            None => found.unexpected.push(format!("Logview {id} 在新版找不到")),
            Some(new) => {
                if let Some(path) = tree_difference(&old["message"], &new["message"]) {
                    found.unexpected.push(format!("Logview {id} 的 {path} 不同"));
                }
            }
        }
    }
    Ok(compared)
}

/// 返回第一处不同的位置。JSON 解析器限制了嵌套层数，所以可以递归。
fn tree_difference(old: &Value, new: &Value) -> Option<String> {
    fn text(value: &Value) -> &str {
        value.as_str().filter(|s| *s != "null").unwrap_or_default()
    }
    if old.is_null() != new.is_null() {
        return Some("message".into());
    }
    if let Some(field) = ["kind", "type", "name", "status", "data"].into_iter().find(|f| text(&old[f]) != text(&new[f])) {
        return Some(field.into());
    }
    if let Some(field) = ["timestamp", "durationMicros"].into_iter().find(|f| old[f] != new[f]) {
        return Some(field.into());
    }
    let children = |v: &Value| v["children"].as_array().cloned().unwrap_or_default();
    let (old, new) = (children(old), children(new));
    if old.len() != new.len() {
        return Some("children 数量".into());
    }
    old.iter().zip(&new).enumerate().find_map(|(i, (a, b))| Some(format!("children[{i}].{}", tree_difference(a, b)?)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn transaction(kind: &str, name: &str, count: u64, sum: u64) -> NamedItem {
        NamedItem { kind: kind.into(), name: name.into(), count, fail_count: 0, min: 1, max: 9, avg: sum as f64 / count as f64, sum, sample_message_id: None }
    }

    fn app(transactions: Vec<NamedItem>, events: &[(&str, &str, u64)]) -> App {
        let mut app = App::default();
        for item in transactions {
            app.add_transaction(item);
        }
        for (kind, name, count) in events {
            app.add_named(false, transaction(kind, name, *count, 0), (*name).to_owned());
        }
        app
    }

    fn compare(old: &App, new: &App) -> (usize, usize) {
        let mut found = Findings::default();
        old.compare(new, "app", &mut found);
        (found.unexpected.len(), found.expected.len())
    }

    #[test]
    fn plain_reports_must_match() {
        let old = app(vec![transaction("SQL", "a", 10, 50)], &[("E", "e", 3)]);
        assert_eq!(compare(&old, &old), (0, 0));
        assert_eq!(compare(&old, &app(vec![transaction("SQL", "a", 10, 60)], &[("E", "e", 3)])), (0, 0));
        assert_eq!(compare(&old, &app(vec![transaction("SQL", "a", 10, 49)], &[("E", "e", 3)])), (1, 0));
        assert_eq!(compare(&old, &app(vec![transaction("SQL", "a", 11, 50)], &[("E", "e", 3)])), (1, 0));
        assert_eq!(compare(&old, &app(vec![transaction("SQL", "a", 10, 50)], &[("E", "e", 2)])), (1, 0));
        assert_eq!(compare(&old, &app(vec![], &[("E", "e", 3)])), (1, 0));
        assert_eq!(compare(&app(vec![], &[("E", "e", 3)]), &old), (1, 0));
        // 总耗时差超过次数 × 1 毫秒时，平均值也会超出。
        assert_eq!(compare(&old, &app(vec![transaction("SQL", "a", 10, 61)], &[("E", "e", 3)])), (2, 0));
    }

    #[test]
    fn old_url_names_are_normalized_and_merged() {
        let old = app(vec![transaction("URL", "/o/1", 2, 4), transaction("URL", "/o/2", 3, 6)], &[]);
        assert_eq!(compare(&old, &app(vec![transaction("URL", "/o/{num}", 5, 10)], &[])), (0, 0));
    }

    #[test]
    fn batched_apps_may_only_grow() {
        let old = app(vec![transaction("System", "EventAggregator", 1, 0), transaction("SQL", "a", 1, 0)], &[("Biz", "x", 1)]);
        let grown = app(vec![transaction("System", "EventAggregator", 1, 0), transaction("SQL", "a", 900, 9)], &[("Biz", "x", 57)]);
        assert_eq!(compare(&old, &grown), (0, 2));
        assert_eq!(compare(&grown, &old), (2, 0));
    }

    #[test]
    fn truncated_transactions_lose_at_most_one_count_per_segment() {
        let old = app(vec![transaction("Task", "big", 3, 30)], &[("RemoteCall", "Next", 2)]);
        assert_eq!(compare(&old, &app(vec![transaction("Task", "big", 1, 30)], &[("RemoteCall", "Next", 2)])), (0, 1));
        let shorter = app(vec![transaction("Task", "big", 3, 30)], &[("RemoteCall", "Next", 1)]);
        assert_eq!(compare(&shorter, &app(vec![transaction("Task", "big", 1, 30)], &[("RemoteCall", "Next", 1)])), (1, 0));
    }

    #[test]
    fn problems_and_heartbeats() {
        let problem = |status: &str, kind: &str, name: &str| ProblemItem { status: status.into(), kind: kind.into(), name: name.into(), count: 1, message_ids: vec![] };
        let (mut old, mut new) = (App::default(), App::default());
        old.add_problem(problem("failure", "URL", "/a/1"));
        old.add_problem(problem("URL", "URL", "/a/1"));
        new.add_problem(problem("failure", "URL", "/a/{num}"));
        new.add_problem(problem("URL", "URL", "/a/1"));
        assert_eq!(compare(&old, &new), (0, 0));
        new.problems.clear();
        new.heartbeats.insert("10.0.0.1".into());
        assert_eq!(compare(&old, &new), (3, 0));
    }

    #[test]
    fn domains() {
        let set = |names: &[&str]| names.iter().map(|n| (*n).to_owned()).collect::<BTreeSet<_>>();
        let mut found = Findings::default();
        compare_domains(&set(&["a", "shop"]), &set(&["Shop", "shop", "text"]), &mut found);
        assert_eq!(found.unexpected, ["应用 a 只在旧版出现"]);
        assert_eq!(found.expected, ["应用 Shop 只在新版出现，因为旧版不区分大小写", "应用 text 只在新版出现"]);
    }

    #[test]
    fn logview_trees() {
        let leaf = |data: Value| json!({"kind": "event", "type": "E", "name": "e", "status": "0", "data": data, "timestamp": 1, "durationMicros": 0, "children": []});
        let tree =
            |child: Value| json!({"kind": "transaction", "type": "T", "name": "t", "status": "0", "data": "", "timestamp": 1, "durationMicros": 5, "children": [child]});
        for data in [json!("null"), json!(null), json!("")] {
            assert_eq!(tree_difference(&tree(leaf(data)), &tree(leaf(json!("")))), None);
        }
        assert_eq!(tree_difference(&tree(leaf(json!("a"))), &tree(leaf(json!("b")))).as_deref(), Some("children[0].data"));
        assert_eq!(tree_difference(&json!(null), &tree(leaf(json!("")))).as_deref(), Some("message"));
    }

    fn backend(count: u64, data: &'static str) -> Backend {
        crate::http::tests::serve(move |path| {
            let data = match path.split('?').next().unwrap() {
                "/api/overview" => {
                    json!({"period": if path.contains("period=") { "2026-12-25T10:00" } else { "2026-12-25T11:00" }, "domains": ["app"], "received": 1, "lost": 0})
                }
                "/api/reports/transaction" => {
                    json!({"items": [{"type": "SQL", "name": "a", "count": count, "failCount": 0, "failPercent": 0, "min": 1, "max": 1, "avg": 1, "sum": count, "sampleMessageId": "app-1-1-1"}]})
                }
                "/api/logview" => {
                    json!({"message": {"kind": "transaction", "type": "SQL", "name": "a", "status": "0", "data": data, "timestamp": 1, "durationMicros": 1000, "children": []}})
                }
                _ => json!({"items": []}),
            };
            json!({"code": 0, "message": "ok", "data": data}).to_string()
        })
    }

    #[test]
    fn exit_status_follows_unexpected_differences() {
        let args = |old, new, period: &str| Args { old, new, period: period.into() };
        assert!(run(&args(backend(3, "x"), backend(3, "x"), "2026-12-25T10:00")).is_ok());
        assert!(run(&args(backend(3, "x"), backend(4, "x"), "2026-12-25T10:00")).is_err());
        assert!(run(&args(backend(3, "x"), backend(3, "y"), "2026-12-25T10:00")).is_err());
    }
}
