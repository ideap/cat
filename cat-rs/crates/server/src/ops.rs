//! 运营配置：项目、采样与路由、过滤、容量、慢调用阈值、机器分组、拓扑、展示策略和业务指标。整体存为 `cat_config` 的一行。
use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::report::extended::{MAX_ENTRIES, MAX_SERIES};
use crate::report::model::{MAX_IPS, MAX_MACHINES, MAX_METRICS, MAX_NAMES, MAX_PROBLEMS, MAX_TYPES};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Ops {
    pub projects: Vec<Project>,
    /// 不接收消息的应用。
    pub blocked_domains: BTreeSet<String>,
    /// 不进入异常大盘、拓扑和统计排行的应用，自身报表照常。
    pub ignored_domains: BTreeSet<String>,
    /// 应用 -> 分组名 -> 机器 IP。
    pub domain_groups: BTreeMap<String, BTreeMap<String, Vec<String>>>,
    /// 拓扑大盘的判断阈值。
    pub topology: Topology,
    /// 不统计的事务；名称为空或 `*` 时丢弃整个类型。
    pub filters: Vec<Filter>,
    pub limits: Limits,
    /// 应用 -> 单独的容量上限。
    pub domain_limits: BTreeMap<String, Limits>,
    /// 应用 -> 慢调用类别 -> 下限毫秒数。键 `default` 对所有应用生效。
    pub long_thresholds: BTreeMap<String, BTreeMap<String, u64>>,
    /// 应用 -> 保留分钟级分位数曲线的事务类型。键 `default` 对所有应用生效。
    pub tp_types: BTreeMap<String, Vec<String>>,
    pub router: Routing,
    pub all_report: Vec<AllReport>,
    pub storage_groups: Vec<StorageGroup>,
    pub heartbeat_display: Vec<HeartbeatDisplay>,
    pub business: Vec<BusinessItem>,
    /// 看板名 -> 跨应用的指标。
    pub dashboards: BTreeMap<String, Vec<MetricRef>>,
    pub baseline: Baseline,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Project {
    pub domain: String,
    pub group: String,
    pub owner: String,
    pub contact: String,
    pub sample: Option<f64>,
    /// 优先下发的集群节点标识。
    pub nodes: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Filter {
    pub domain: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub name: String,
}

/// 每个应用每小时的容量上限。超出的类型和名称归入 `OTHERS`，总数不变。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Limits {
    pub max_types: usize,
    pub max_names: usize,
    pub max_problems: usize,
    pub max_machines: usize,
    pub max_metrics: usize,
    pub max_links: usize,
    pub max_series: usize,
    /// 全局生效：跨应用报表扫描的应用数、调用链展开的 span 数。
    pub max_domains: usize,
    pub max_trace_spans: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_types: MAX_TYPES,
            max_names: MAX_NAMES,
            max_problems: MAX_PROBLEMS,
            max_machines: MAX_MACHINES,
            max_metrics: MAX_METRICS,
            max_links: MAX_ENTRIES,
            max_series: MAX_SERIES,
            max_domains: 5000,
            max_trace_spans: 5000,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Topology {
    pub warning_percent: f64,
    pub error_percent: f64,
    pub rules: Vec<TopologyRule>,
    /// 产品线 -> 每行显示的节点数。
    pub columns: BTreeMap<String, u32>,
}

impl Default for Topology {
    fn default() -> Self {
        Self { warning_percent: 1.0, error_percent: 5.0, rules: Vec::new(), columns: BTreeMap::new() }
    }
}

/// 按类型、节点或边设置的阈值。`from` 为空且 `to` 非空时是节点规则，都为空时对该类型的边和节点生效。值为 0 的条件不参与判断。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct TopologyRule {
    #[serde(rename = "type")]
    pub kind: String,
    pub from: String,
    pub to: String,
    /// 调用次数不超过它时视为正常。
    pub min_count: u64,
    pub warning_fail: u64,
    pub error_fail: u64,
    pub warning_ms: f64,
    pub error_ms: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Routing {
    /// 节点 -> 权重和启停。
    pub servers: BTreeMap<String, ServerWeight>,
    /// 服务器组 -> 节点。
    pub server_groups: BTreeMap<String, Vec<String>>,
    pub policies: Vec<NetworkPolicy>,
    /// 追加在末尾的备用地址 `ip:port`。
    pub backup: String,
    pub start_types: String,
    pub match_types: String,
}

impl Default for Routing {
    fn default() -> Self {
        Self {
            servers: BTreeMap::new(),
            server_groups: BTreeMap::new(),
            policies: Vec::new(),
            backup: String::new(),
            start_types: "Cache.;Squirrel.".into(),
            match_types: "SQL".into(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ServerWeight {
    pub weight: f64,
    pub enabled: bool,
}

impl Default for ServerWeight {
    fn default() -> Self {
        Self { weight: 1.0, enabled: true }
    }
}

/// 应用和客户端 IP 前缀都匹配时，使用指定服务器组，或让客户端停止上报。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct NetworkPolicy {
    pub name: String,
    pub networks: Vec<String>,
    pub domains: Vec<String>,
    pub server_group: String,
    pub block: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct AllReport {
    pub report: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub name: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct StorageGroup {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub title: String,
    pub group: String,
    pub link: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct HeartbeatDisplay {
    pub metric: String,
    pub title: String,
    pub unit: String,
    /// 展示值 = 原值 / scale，0 表示不换算。
    pub scale: f64,
    /// 展示相邻两分钟的增量。
    pub delta: bool,
    pub order: i32,
    pub hidden: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct BusinessItem {
    pub domain: String,
    pub id: String,
    pub title: String,
    pub unit: String,
    pub order: i32,
    /// count / sum / avg
    pub show: String,
    pub alarm: bool,
    /// 自定义指标表达式，如 `${#shop#,#paid#,#count#} / ${#shop#,#created#,#count#} * 100`。
    pub expression: String,
}

impl Default for BusinessItem {
    fn default() -> Self {
        Self {
            domain: String::new(),
            id: String::new(),
            title: String::new(),
            unit: String::new(),
            order: 0,
            show: "count".into(),
            alarm: true,
            expression: String::new(),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct MetricRef {
    pub domain: String,
    pub id: String,
}

/// 基线 = 前若干天同一分钟的加权平均。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Baseline {
    pub days: Vec<i64>,
    pub weights: Vec<f64>,
}

impl Default for Baseline {
    fn default() -> Self {
        Self { days: (1..=7).collect(), weights: vec![1.0; 7] }
    }
}

pub fn any(pattern: &str) -> bool {
    pattern.is_empty() || pattern == "*"
}

pub fn hit(pattern: &str, value: &str) -> bool {
    any(pattern) || pattern == value
}

fn per_domain<'a, T>(map: &'a BTreeMap<String, T>, domain: &str) -> Option<&'a T> {
    map.get(domain).or_else(|| map.get("default"))
}

/// 原版 LongExecutionProblemHandler 的分档。
pub const LONG_KINDS: [(&str, &[u64]); 5] = [
    ("long-url", &[1000, 2000, 3000, 5000]),
    ("long-sql", &[100, 500, 1000, 3000, 5000]),
    ("long-service", &[50, 100, 500, 1000, 3000, 5000]),
    ("long-call", &[100, 500, 1000, 3000, 5000]),
    ("long-cache", &[10, 50, 100, 500]),
];

impl Ops {
    pub fn project(&self, domain: &str) -> Option<&Project> {
        self.projects.iter().find(|p| p.domain == domain)
    }

    pub fn limits_for(&self, domain: &str) -> Limits {
        self.domain_limits.get(domain).copied().unwrap_or(self.limits)
    }

    pub fn tiers(&self, domain: &str) -> Vec<(&'static str, Vec<u64>)> {
        let custom = per_domain(&self.long_thresholds, domain);
        LONG_KINDS
            .iter()
            .map(|(kind, tiers)| {
                let mut tiers = tiers.to_vec();
                if let Some(&floor) = custom.and_then(|c| c.get(*kind)) {
                    tiers.retain(|t| *t > floor);
                    tiers.insert(0, floor);
                }
                (*kind, tiers)
            })
            .collect()
    }

    pub fn discarded(&self, domain: &str) -> Vec<(String, String)> {
        self.filters.iter().filter(|f| hit(&f.domain, domain)).map(|f| (f.kind.clone(), f.name.clone())).collect()
    }

    pub fn tp_for(&self, domain: &str) -> Vec<String> {
        per_domain(&self.tp_types, domain).cloned().unwrap_or_default()
    }

    pub fn policy(&self, domain: &str, ip: &str) -> Option<&NetworkPolicy> {
        self.router.policies.iter().find(|p| {
            (p.domains.is_empty() || p.domains.iter().any(|d| hit(d, domain)))
                && (p.networks.is_empty() || p.networks.iter().any(|n| ip.starts_with(n.trim_end_matches('*'))))
        })
    }

    pub fn business_item(&self, domain: &str, id: &str) -> Option<&BusinessItem> {
        self.business.iter().find(|b| b.domain == domain && b.id == id)
    }

    pub fn weights(&self) -> Vec<(i64, f64)> {
        self.baseline.days.iter().copied().zip(self.baseline.weights.iter().copied()).collect()
    }

    pub fn validate(&self) -> Result<(), String> {
        let mut seen = BTreeSet::new();
        for p in &self.projects {
            if p.domain.trim().is_empty() || !seen.insert(&p.domain) {
                return Err(format!("项目应用名为空或重复: {}", p.domain));
            }
            if let Some(sample) = p.sample {
                crate::config::parse_sample(&sample.to_string())?;
            }
        }
        let t = &self.topology;
        if !(0.0..=100.0).contains(&t.warning_percent) || !(t.warning_percent..=100.0).contains(&t.error_percent) {
            return Err("拓扑阈值需满足 0 ≤ 警告 ≤ 错误 ≤ 100".into());
        }
        for l in std::iter::once(&self.limits).chain(self.domain_limits.values()) {
            let all = [l.max_types, l.max_names, l.max_problems, l.max_machines, l.max_metrics, l.max_links, l.max_series, l.max_domains, l.max_trace_spans];
            if all.iter().any(|v| !(1..=1_000_000).contains(v)) || l.max_machines > MAX_IPS {
                return Err(format!("容量上限需在 1 到 1000000 之间，机器数不超过 {MAX_IPS}"));
            }
        }
        for (kind, floor) in self.long_thresholds.values().flatten() {
            if *floor == 0 || !LONG_KINDS.iter().any(|(k, _)| k == kind) {
                return Err(format!("慢调用阈值无效: {kind}"));
            }
        }
        let r = &self.router;
        let safe = |s: &str| !s.chars().any(|c| matches!(c, '"' | '<' | '>' | '&' | '\\') || c.is_control());
        if !safe(&r.start_types) || !safe(&r.match_types) || (!r.backup.is_empty() && r.backup.parse::<std::net::SocketAddrV4>().is_err()) {
            return Err("客户端聚合类型含非法字符，或备用地址不是 ip:port".into());
        }
        if r.servers.values().any(|s| !(s.weight > 0.0 && s.weight <= 1000.0)) {
            return Err("节点权重需大于 0 且不超过 1000".into());
        }
        if let Some(p) = r.policies.iter().find(|p| !p.server_group.is_empty() && !r.server_groups.contains_key(&p.server_group)) {
            return Err(format!("服务器组不存在: {}", p.server_group));
        }
        if self.all_report.iter().any(|a| !matches!(a.report.as_str(), "transaction" | "event") || a.kind.is_empty()) {
            return Err("全站汇总只支持 transaction、event，且需要类型".into());
        }
        if self.storage_groups.iter().any(|g| !g.link.is_empty() && !g.link.starts_with("http://") && !g.link.starts_with("https://")) {
            return Err("存储链接需以 http:// 或 https:// 开头".into());
        }
        for (i, b) in self.business.iter().enumerate() {
            if b.domain.is_empty() || b.id.is_empty() || !matches!(b.show.as_str(), "count" | "sum" | "avg") {
                return Err(format!("业务指标 {} 需填写应用、标识和展示方式", b.id));
            }
            if self.business[..i].iter().any(|o| o.domain == b.domain && o.id == b.id) {
                return Err(format!("业务指标重复: {} {}", b.domain, b.id));
            }
            if !b.expression.is_empty() {
                crate::expr::Expr::parse(&b.expression).map_err(|e| format!("业务指标 {}: {e}", b.id))?;
            }
        }
        let b = &self.baseline;
        if b.days.is_empty() || b.days.len() > 30 || b.days.len() != b.weights.len() || b.days.iter().any(|d| !(1..=90).contains(d)) {
            return Err("基线需 1 到 30 个取值，天数为 1 到 90，权重个数相同".into());
        }
        if b.weights.iter().any(|w| *w <= 0.0) {
            return Err("基线权重需大于 0".into());
        }
        Ok(())
    }
}

impl Topology {
    /// `from` 为空时查节点规则，否则查边规则。更具体的规则优先。
    pub fn rule(&self, kind: &str, from: &str, to: &str) -> Option<&TopologyRule> {
        self.rules
            .iter()
            .filter(|r| hit(&r.kind, kind) && hit(&r.to, to))
            .filter(|r| if from.is_empty() { r.from.is_empty() } else { (!r.from.is_empty() && hit(&r.from, from)) || (r.from.is_empty() && any(&r.to)) })
            .max_by_key(|r| (!r.from.is_empty(), !any(&r.to), !any(&r.kind)))
    }
}
