//! 问题明细（原版分级慢调用、线程分组、每分钟分布）和分钟级分位数。
use std::collections::BTreeMap;

use cat_protocol::{MessageTree, duration_bucket};
use serde::{Deserialize, Serialize};

use super::extended::{is_cache, is_call, is_exception, is_service};
use super::model::{OTHERS, quantile};
use crate::ops::{Limits, Ops, hit};

const MAX_THREADS: usize = 200;
const SAMPLES: usize = 10;

/// 一个应用在采集时使用的配置。
#[derive(Debug, Clone)]
pub struct Tuning {
    pub limits: Limits,
    pub tiers: Vec<(&'static str, Vec<u64>)>,
    pub discarded: Vec<(String, String)>,
    pub tp_types: Vec<String>,
}

impl Default for Tuning {
    fn default() -> Self {
        Self::of(&Ops::default(), "")
    }
}

impl Tuning {
    pub fn of(ops: &Ops, domain: &str) -> Self {
        Self { limits: ops.limits_for(domain), tiers: ops.tiers(domain), discarded: ops.discarded(domain), tp_types: ops.tp_for(domain) }
    }

    pub fn discards(&self, kind: &str, name: &str) -> bool {
        self.discarded.iter().any(|(t, n)| t == kind && hit(n, name))
    }

    /// 落在哪一档慢调用。
    pub fn tier(&self, kind: &str, ms: u64) -> Option<(&'static str, u64)> {
        let category = long_kind(kind)?;
        let (category, tiers) = self.tiers.iter().find(|(k, _)| *k == category)?;
        tiers.iter().rev().find(|t| ms >= **t).map(|t| (*category, *t))
    }
}

pub fn long_kind(kind: &str) -> Option<&'static str> {
    match kind {
        "URL" => Some("long-url"),
        "SQL" => Some("long-sql"),
        k if is_cache(k) => Some("long-cache"),
        k if is_call(k) => Some("long-call"),
        k if is_service(k) => Some("long-service"),
        _ => None,
    }
}

pub fn problem_kind<'a>(status: &'a str, kind: &'a str) -> &'a str {
    match status {
        "failure" => kind,
        s if is_exception(s) => "error",
        s => s,
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Slice {
    pub count: u64,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub message_ids: Vec<String>,
}

impl Slice {
    fn add(&mut self, count: u64, ids: &[String]) {
        self.count += count;
        for id in ids {
            if self.message_ids.len() < SAMPLES && !id.is_empty() && !self.message_ids.contains(id) {
                self.message_ids.push(id.clone());
            }
        }
    }
}

/// `(原版问题类型, 名称)`。失败事务的类型就是事务类型。
pub type IssueKey = (String, String);

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Issue {
    pub tiers: BTreeMap<u64, Slice>,
    /// 线程组 -> 分钟。
    pub threads: BTreeMap<String, BTreeMap<u32, Slice>>,
}

impl Issue {
    pub fn add(&mut self, tier: u64, thread: &str, minute: Option<u32>, count: u64, ids: &[String]) {
        self.tiers.entry(tier).or_default().add(count, ids);
        let thread = if self.threads.len() < MAX_THREADS || self.threads.contains_key(thread) { thread } else { OTHERS };
        if let (Some(minute), false) = (minute, thread.is_empty()) {
            self.threads.entry(thread.to_owned()).or_default().entry(minute).or_default().add(count, ids);
        }
    }

    pub fn merge(&mut self, other: &Self) {
        for (t, s) in &other.tiers {
            self.tiers.entry(*t).or_default().add(s.count, &s.message_ids);
        }
        for (thread, minutes) in &other.threads {
            let into = self.threads.entry(thread.clone()).or_default();
            for (m, s) in minutes {
                into.entry(*m).or_default().add(s.count, &s.message_ids);
            }
        }
    }

    pub fn count(&self) -> u64 {
        self.tiers.values().map(|s| s.count).sum()
    }
}

pub fn thread_of<'a>(tree: &'a MessageTree<'_>) -> &'a str {
    [&tree.thread_group, &tree.thread_name, &tree.thread_id].into_iter().map(|s| s.as_ref()).find(|s| !s.is_empty() && *s != "null").unwrap_or("unknown")
}

#[derive(Serialize, Deserialize)]
pub struct IssueItem {
    #[serde(rename = "type")]
    kind: String,
    name: String,
    tiers: BTreeMap<u64, Slice>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    threads: BTreeMap<String, BTreeMap<u32, Slice>>,
}

pub type Issues = BTreeMap<IssueKey, Issue>;

pub fn issue<'m>(issues: &'m mut Issues, max: usize, kind: &str, name: &str) -> &'m mut Issue {
    let mut key = (kind.to_owned(), name.to_owned());
    if issues.len() >= max && !issues.contains_key(&key) {
        key = (OTHERS.into(), OTHERS.into());
    }
    issues.entry(key).or_default()
}

pub fn issue_items(issues: &Issues) -> Vec<IssueItem> {
    issues.iter().map(|((kind, name), i)| IssueItem { kind: kind.clone(), name: name.clone(), tiers: i.tiers.clone(), threads: i.threads.clone() }).collect()
}

pub fn absorb_issues(issues: &mut Issues, items: Vec<IssueItem>) {
    for i in items {
        issues.entry((i.kind, i.name)).or_default().merge(&Issue { tiers: i.tiers, threads: i.threads });
    }
}

/// 分钟级耗时分布：`(类型, 名称)` -> 分钟 -> 桶。名称为 `*` 的是类型汇总。
pub type Tp = BTreeMap<(String, String), BTreeMap<u32, BTreeMap<u32, u64>>>;

#[derive(Serialize, Deserialize)]
pub struct TpItem {
    #[serde(rename = "type")]
    kind: String,
    name: String,
    minutes: BTreeMap<u32, BTreeMap<u32, u64>>,
}

pub fn add_tp(tp: &mut Tp, max: usize, kind: &str, name: &str, minute: u32, bucket: u32, n: u64) {
    for name in ["*", name] {
        let key = (kind.to_owned(), name.to_owned());
        if tp.len() >= max && !tp.contains_key(&key) {
            continue;
        }
        *tp.entry(key).or_default().entry(minute).or_default().entry(bucket).or_default() += n;
    }
}

pub fn tp_bucket(us: u64) -> u32 {
    duration_bucket(us / 1000)
}

pub fn tp_items(tp: &Tp) -> Vec<TpItem> {
    tp.iter().map(|((kind, name), minutes)| TpItem { kind: kind.clone(), name: name.clone(), minutes: minutes.clone() }).collect()
}

pub fn absorb_tp(tp: &mut Tp, items: Vec<TpItem>) {
    for i in items {
        let into = tp.entry((i.kind, i.name)).or_default();
        for (m, buckets) in i.minutes {
            for (b, n) in buckets {
                *into.entry(m).or_default().entry(b).or_default() += n;
            }
        }
    }
}

pub const LINES: [(&str, u64); 6] = [("line50", 5000), ("line90", 9000), ("line95", 9500), ("line99", 9900), ("line999", 9990), ("line9999", 9999)];

pub fn lines(buckets: &BTreeMap<u32, u64>) -> BTreeMap<&'static str, u32> {
    LINES.iter().map(|(name, q)| (*name, quantile(buckets, *q))).collect()
}
