//! 运营配置：项目、按应用采样与路由、过滤、机器分组、拓扑阈值。整体存为 `cat_config` 的一行。
use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Ops {
    pub projects: Vec<Project>,
    /// 不接收消息的应用。
    pub blocked_domains: BTreeSet<String>,
    /// 应用 -> 分组名 -> 机器 IP。
    pub domain_groups: BTreeMap<String, BTreeMap<String, Vec<String>>>,
    /// 拓扑大盘的判断阈值：失败率百分比。
    pub topology: Topology,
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

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Topology {
    pub warning_percent: f64,
    pub error_percent: f64,
}

impl Default for Topology {
    fn default() -> Self {
        Self { warning_percent: 1.0, error_percent: 5.0 }
    }
}

impl Ops {
    pub fn project(&self, domain: &str) -> Option<&Project> {
        self.projects.iter().find(|p| p.domain == domain)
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
        Ok(())
    }
}
