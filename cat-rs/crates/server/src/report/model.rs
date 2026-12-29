use std::collections::{BTreeMap, BTreeSet};

use cat_protocol::{Batch, duration_bucket};
use serde::{Deserialize, Serialize};

pub const OTHERS: &str = "OTHERS";
pub const MAX_TYPES: usize = 100;
pub const MAX_NAMES: usize = 500;
pub const MAX_PROBLEMS: usize = 1000;
pub const MAX_IPS: usize = 2000;
pub const MAX_METRICS: usize = 1000;
pub const MAX_SAMPLES: usize = 20;
/// 每个应用每小时单独保存明细的机器数，与 IP 列表上限相同。
pub const MAX_MACHINES: usize = MAX_IPS;
pub const MAX_CODES: usize = 100;

/// `hourly_report.content` 的外层结构，也是接口 `data` 的结构。Java 写的旧行缺少的字段取默认值。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ReportContent<T> {
    pub domain: String,
    pub period: String,
    pub ips: BTreeSet<String>,
    pub items: Vec<T>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct NamedItem {
    #[serde(rename = "type")]
    pub kind: String,
    pub name: String,
    pub count: u64,
    pub fail_count: u64,
    pub fail_percent: f64,
    pub min: u64,
    pub max: u64,
    pub avg: f64,
    pub sum: u64,
    pub sample_message_id: String,
    pub line95: u32,
    pub line99: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sum_us: Option<u64>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub durations: BTreeMap<u32, u64>,
    /// 只入库；接口通过明细查询提供。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<Box<Detail>>,
}

/// 平方和（毫秒²，用于标准差）、失败和最慢样本、失败状态码分布。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Detail {
    #[serde(skip_serializing_if = "is_zero")]
    pub sq: f64,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub fail: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub longest: String,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub codes: BTreeMap<String, u64>,
}

fn is_zero(v: &f64) -> bool {
    *v == 0.0
}

impl Detail {
    pub fn code(&mut self, code: &str, n: u64) {
        let code = code.char_indices().nth(128).map_or(code, |(i, _)| &code[..i]);
        let code = if self.codes.len() < MAX_CODES || self.codes.contains_key(code) { code } else { OTHERS };
        *self.codes.entry(code.to_owned()).or_default() += n;
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ProblemItem {
    pub status: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub name: String,
    pub count: u64,
    pub message_ids: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct HeartbeatItem {
    pub ip: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub name: String,
    pub timestamp: i64,
    pub data: String,
}

/// `kind` 是 `count`、`duration` 或 `latest`。`latest` 的最新值放在 `count` 里。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct MetricItem {
    pub name: String,
    pub tags: String,
    pub kind: String,
    pub count: u64,
    pub sum: f64,
    pub avg: f64,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct MetricStat {
    pub kind: String,
    pub count: u64,
    pub sum: f64,
}

impl MetricStat {
    pub fn add(&mut self, kind: &str, count: u64, sum: f64) {
        if kind == "latest" {
            self.count = count;
            return;
        }
        // 总和为 0 的耗时指标，客户端会按计数上报。
        if kind == "duration" && self.kind != kind {
            kind.clone_into(&mut self.kind);
        }
        self.count += count;
        self.sum += sum;
    }
    pub fn to_item(&self, name: &str, tags: &str) -> MetricItem {
        let avg = if self.count == 0 { 0.0 } else { self.sum / self.count as f64 };
        MetricItem { name: name.into(), tags: tags.into(), kind: self.kind.clone(), count: self.count, sum: self.sum, avg }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct NamedStat {
    pub count: u64,
    pub fail: u64,
    pub sum_us: u64,
    pub min_ms: Option<u64>,
    pub max_ms: u64,
    pub sample: String,
    pub durations: BTreeMap<u32, u64>,
    pub detail: Option<Box<Detail>>,
}

impl NamedStat {
    /// 事务和事件报表额外记录的明细。
    pub fn note(&mut self, status: &str, duration_us: Option<u64>, sample: &str) {
        let d = self.detail.get_or_insert_default();
        if status != "0" {
            d.code(status, 1);
            if d.fail.is_empty() {
                sample.clone_into(&mut d.fail);
            }
        }
        if let Some(us) = duration_us {
            let ms = us / 1000;
            d.sq += (us as f64 / 1000.0).powi(2);
            if d.longest.is_empty() || ms > self.max_ms {
                sample.clone_into(&mut d.longest);
            }
        }
    }
    pub fn note_batch(&mut self, b: &Batch) {
        let d = self.detail.get_or_insert_default();
        d.sq += b.durations.iter().map(|(ms, n)| f64::from(*ms).powi(2) * *n as f64).sum::<f64>();
        if b.fail > 0 {
            d.code("batch", b.fail);
        }
    }
    pub fn std(&self) -> f64 {
        let sq = self.detail.as_ref().map_or(0.0, |d| d.sq);
        if self.count == 0 || sq == 0.0 {
            return 0.0;
        }
        let mean = self.sum_us as f64 / 1000.0 / self.count as f64;
        ((sq / self.count as f64 - mean * mean).max(0.0).sqrt() * 100.0).round() / 100.0
    }
    fn observe(&mut self, ms: u64) {
        self.min_ms = Some(self.min_ms.map_or(ms, |m| m.min(ms)));
        self.max_ms = self.max_ms.max(ms);
    }
    pub fn add_event(&mut self, success: bool, sample: &str) {
        self.count += 1;
        self.fail += u64::from(!success);
        if self.sample.is_empty() {
            sample.clone_into(&mut self.sample);
        }
    }
    pub fn add_transaction(&mut self, success: bool, duration_us: u64, sample: &str) {
        self.add_event(success, sample);
        let ms = duration_us / 1000;
        self.sum_us = self.sum_us.saturating_add(duration_us);
        self.observe(ms);
        *self.durations.entry(duration_bucket(ms)).or_default() += 1;
    }
    /// 客户端预聚合数据没有单条样本；最小值和最大值只能取桶值。
    pub fn add_batch(&mut self, b: &Batch) {
        self.count += b.count;
        self.fail += b.fail;
        self.sum_us = self.sum_us.saturating_add(b.sum_ms.saturating_mul(1000));
        for (bucket, n) in &b.durations {
            if *n > 0 {
                self.observe(u64::from(*bucket));
                *self.durations.entry(*bucket).or_default() += n;
            }
        }
    }
    pub fn merge(&mut self, other: &Self) {
        self.count += other.count;
        self.fail += other.fail;
        self.sum_us = self.sum_us.saturating_add(other.sum_us);
        if let Some(o) = &other.detail {
            let d = self.detail.get_or_insert_default();
            d.sq += o.sq;
            if d.fail.is_empty() {
                d.fail.clone_from(&o.fail);
            }
            if !o.longest.is_empty() && (d.longest.is_empty() || other.max_ms > self.max_ms) {
                d.longest.clone_from(&o.longest);
            }
            for (code, n) in &o.codes {
                d.code(code, *n);
            }
        }
        if let Some(m) = other.min_ms {
            self.observe(m);
        }
        self.max_ms = self.max_ms.max(other.max_ms);
        if self.sample.is_empty() {
            self.sample.clone_from(&other.sample);
        }
        for (bucket, n) in &other.durations {
            *self.durations.entry(*bucket).or_default() += n;
        }
    }
    pub fn to_item(&self, kind: &str, name: &str) -> NamedItem {
        let per = |v: f64| if self.count == 0 { 0.0 } else { v / self.count as f64 };
        NamedItem {
            kind: kind.into(),
            name: name.into(),
            count: self.count,
            fail_count: self.fail,
            fail_percent: per(self.fail as f64 * 100.0),
            min: self.min_ms.unwrap_or(0),
            max: self.max_ms,
            avg: (per(self.sum_us as f64 / 1000.0) * 100.0).round() / 100.0,
            sum: self.sum_us / 1000,
            sample_message_id: self.sample.clone(),
            line95: percentile(&self.durations, 95),
            line99: percentile(&self.durations, 99),
            sum_us: Some(self.sum_us),
            durations: self.durations.clone(),
            detail: self.detail.clone(),
        }
    }
    pub fn from_item(i: &NamedItem) -> Self {
        Self {
            count: i.count,
            fail: i.fail_count,
            sum_us: i.sum_us.unwrap_or(i.sum * 1000),
            // 只有批量计数、没有耗时桶的项，`min` 是占位的 0；Java 旧行没有 `sumUs`，它的 `min` 是真实值。
            min_ms: (i.count > 0 && (i.sum_us.is_none() || !i.durations.is_empty())).then_some(i.min),
            max_ms: i.max,
            sample: i.sample_message_id.clone(),
            durations: i.durations.clone(),
            detail: i.detail.clone(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ReportKind {
    Transaction,
    Event,
    Problem,
    Heartbeat,
    Business,
    Cross,
    Dependency,
    Matrix,
    Storage,
    Series,
    /// 各机器的分钟曲线。
    MachineSeries,
    /// 节点自监控，存放在保留的应用名下。
    State,
}

impl ReportKind {
    pub const ALL: [Self; 10] =
        [Self::Transaction, Self::Event, Self::Problem, Self::Heartbeat, Self::Business, Self::Cross, Self::Dependency, Self::Matrix, Self::Storage, Self::Series];

    pub fn stored() -> impl Iterator<Item = Self> {
        Self::ALL.into_iter().chain([Self::MachineSeries, Self::State])
    }

    pub fn has_history(self) -> bool {
        !matches!(self, Self::Series | Self::MachineSeries)
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Transaction => "transaction",
            Self::Event => "event",
            Self::Problem => "problem",
            Self::Heartbeat => "heartbeat",
            Self::Business => "business",
            Self::Cross => "cross",
            Self::Dependency => "dependency",
            Self::Matrix => "matrix",
            Self::Storage => "storage",
            Self::Series => "series",
            Self::MachineSeries => "machineSeries",
            Self::State => "state",
        }
    }
    pub fn parse(name: &str) -> Option<Self> {
        Self::stored().find(|k| k.as_str() == name)
    }
}

/// 从最大的桶往下数，跳过 `total * (100 - p) / 100` 条后所在的桶。
pub fn percentile(durations: &BTreeMap<u32, u64>, percent: u64) -> u32 {
    let mut remaining = durations.values().sum::<u64>() * (100 - percent) / 100;
    for (bucket, n) in durations.iter().rev() {
        if remaining < *n {
            return *bucket;
        }
        remaining -= n;
    }
    0
}

/// 万分位分位数，如 9990 表示 99.9%。
pub fn quantile(durations: &BTreeMap<u32, u64>, per_ten_thousand: u64) -> u32 {
    let mut remaining = durations.values().sum::<u64>() * (10_000 - per_ten_thousand) / 10_000;
    for (bucket, n) in durations.iter().rev() {
        if remaining < *n {
            return *bucket;
        }
        remaining -= n;
    }
    0
}

/// 原版耗时分布：按 2 的幂归档，最大 65536 毫秒。
pub fn distribution(durations: &BTreeMap<u32, u64>) -> BTreeMap<u32, u64> {
    let mut out = BTreeMap::new();
    for (ms, n) in durations {
        *out.entry((*ms).clamp(1, 65536).next_power_of_two()).or_default() += n;
    }
    out
}
