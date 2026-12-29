//! 集群成员与节点自监控（State）。各节点共享 MySQL，登记自己并定期刷新其他节点。
use std::collections::{BTreeMap, VecDeque};
use std::sync::{PoisonError, RwLock};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::app::AppState;
use crate::logview::fnv1a64;
use crate::report::service::normalize_domain;
use crate::time::now_ms;

const BEAT: Duration = Duration::from_secs(5);
const EXPIRE_MS: i64 = 20_000;
const MAX_STATE_DOMAINS: usize = 2000;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct NodeStats {
    pub started_ms: i64,
    pub received: u64,
    pub bytes: u64,
    pub lost_decode: u64,
    pub lost_time: u64,
    pub blocked: u64,
    pub logview_dropped: u64,
    pub connections: u64,
    /// 最近 60 分钟每分钟的 `(分钟时间戳, 接收数, 字节数, 丢失数)`。
    pub traffic: VecDeque<[u64; 4]>,
    /// 应用 -> `(接收数, 字节数)`。
    pub domains: BTreeMap<String, (u64, u64)>,
}

impl NodeStats {
    pub fn count(&mut self, now: i64, domain: Option<&str>, bytes: u64) {
        let minute = (now / 60_000 * 60_000) as u64;
        if self.traffic.back().is_none_or(|t| t[0] < minute) {
            self.traffic.push_back([minute, 0, 0, 0]);
            if self.traffic.len() > 60 {
                self.traffic.pop_front();
            }
        }
        let slot = self.traffic.back_mut().expect("just pushed");
        let Some(domain) = domain else {
            slot[3] += 1;
            return;
        };
        slot[1] += 1;
        slot[2] += bytes;
        self.bytes += bytes;
        let domain = normalize_domain(domain);
        if self.domains.len() < MAX_STATE_DOMAINS || self.domains.contains_key(domain) {
            let entry = self.domains.entry(domain.to_owned()).or_default();
            entry.0 += 1;
            entry.1 += bytes;
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Node {
    pub node_id: String,
    pub ip: String,
    pub tcp_port: u16,
    pub http_url: String,
    pub seen_ms: i64,
    pub alive: bool,
    pub leader: bool,
    pub stats: NodeStats,
}

pub struct Cluster {
    pub client: reqwest::Client,
    nodes: RwLock<Vec<Node>>,
}

impl Cluster {
    pub fn new() -> anyhow::Result<Self> {
        let client = reqwest::Client::builder().timeout(Duration::from_secs(5)).redirect(reqwest::redirect::Policy::none()).build()?;
        Ok(Self { client, nodes: RwLock::default() })
    }

    pub fn nodes(&self) -> Vec<Node> {
        self.nodes.read().unwrap_or_else(PoisonError::into_inner).clone()
    }
}

/// 选举存活节点里标识最小的一个执行告警和历史合并。
fn elect(nodes: &mut [Node], now: i64) {
    nodes.sort_by(|a, b| a.node_id.cmp(&b.node_id));
    for n in nodes.iter_mut() {
        n.alive = now - n.seen_ms < EXPIRE_MS;
        n.leader = false;
    }
    if let Some(n) = nodes.iter_mut().find(|n| n.alive) {
        n.leader = true;
    }
}

pub fn local_node(app: &AppState) -> Node {
    let ip = app.runtime().advertise_ip.to_string();
    let (tcp_port, http_port) = app.ports();
    let http_url = if app.settings.node_url.is_empty() { format!("http://{ip}:{http_port}") } else { app.settings.node_url.clone() };
    let node_id = if app.db.clustered() { app.settings.node_id.clone() } else { "local".into() };
    Node { node_id, ip, tcp_port, http_url, seen_ms: now_ms(), alive: true, leader: true, stats: app.node_stats() }
}

pub async fn beat(app: &AppState) -> anyhow::Result<()> {
    let mut me = local_node(app);
    if me.stats.domains.len() > 200 {
        let mut top: Vec<_> = std::mem::take(&mut me.stats.domains).into_iter().collect();
        top.sort_by_key(|(_, (n, _))| std::cmp::Reverse(*n));
        me.stats.domains = top.into_iter().take(200).collect();
    }
    let sql = "INSERT INTO cluster_node(node_id,ip,tcp_port,http_url,seen_ms,stats) VALUES(?,?,?,?,?,?) AS new \
        ON DUPLICATE KEY UPDATE ip=new.ip, tcp_port=new.tcp_port, http_url=new.http_url, seen_ms=new.seen_ms, stats=new.stats";
    let stats = serde_json::to_string(&me.stats)?;
    sqlx::query(sql).bind(&me.node_id).bind(&me.ip).bind(i32::from(me.tcp_port)).bind(&me.http_url).bind(me.seen_ms).bind(stats).execute(&app.db.pool).await?;
    sqlx::query("DELETE FROM cluster_node WHERE seen_ms < ?").bind(now_ms() - 86_400_000).execute(&app.db.pool).await?;
    let rows: Vec<(String, String, i32, String, i64, String)> =
        sqlx::query_as("SELECT node_id, ip, tcp_port, http_url, seen_ms, stats FROM cluster_node WHERE del_flag=0").fetch_all(&app.db.pool).await?;
    let mut nodes: Vec<Node> = rows
        .into_iter()
        .map(|(node_id, ip, port, http_url, seen_ms, stats)| Node {
            node_id,
            ip,
            tcp_port: port as u16,
            http_url,
            seen_ms,
            stats: serde_json::from_str(&stats).unwrap_or_default(),
            ..Default::default()
        })
        .collect();
    elect(&mut nodes, now_ms());
    *app.cluster.nodes.write().unwrap_or_else(PoisonError::into_inner) = nodes;
    app.reload_settings().await
}

pub async fn leave(app: &AppState) {
    if app.db.clustered() {
        let _ = sqlx::query("UPDATE cluster_node SET seen_ms=0 WHERE node_id=?").bind(&app.settings.node_id).execute(&app.db.pool).await;
    }
}

pub async fn run_forever(app: AppState) {
    if !app.db.clustered() {
        return;
    }
    loop {
        if let Err(error) = beat(&app).await {
            tracing::warn!("刷新集群成员失败: {error:#}");
        }
        tokio::time::sleep(BEAT).await;
    }
}

pub fn is_leader(app: &AppState) -> bool {
    !app.db.clustered() || app.cluster.nodes().iter().any(|n| n.leader && n.node_id == app.settings.node_id)
}

/// 全部节点，本节点用实时数据。
pub fn view(app: &AppState) -> Value {
    let mut me = local_node(app);
    if !app.db.clustered() {
        return json!({ "clustered": false, "nodes": [me] });
    }
    let mut nodes = app.cluster.nodes();
    me.leader = is_leader(app);
    match nodes.iter_mut().find(|n| n.node_id == me.node_id) {
        Some(n) => *n = me,
        None => nodes.push(me),
    }
    json!({ "clustered": true, "nodes": nodes })
}

/// 下发给某个应用的节点顺序：配置指定的优先，其余按应用名稳定打散。
pub fn routes(app: &AppState, domain: &str) -> Vec<Node> {
    if !app.db.clustered() {
        return Vec::new();
    }
    let pinned = app.ops().project(domain).map(|p| p.nodes.clone()).unwrap_or_default();
    let mut nodes: Vec<Node> = app.cluster.nodes().into_iter().filter(|n| n.alive).collect();
    nodes.sort_by_key(|n| (pinned.iter().position(|p| *p == n.node_id).unwrap_or(usize::MAX), fnv1a64(format!("{domain}/{}", n.node_id).as_bytes())));
    nodes.truncate(20);
    nodes
}

/// 依次向其他存活节点要本机没有的 Logview 帧。
pub async fn fetch_frame(app: &AppState, message_id: &str) -> Option<Vec<u8>> {
    if !app.db.clustered() {
        return None;
    }
    let query: String =
        message_id.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.".contains(&b) { char::from(b).to_string() } else { format!("%{b:02X}") }).collect();
    for node in app.cluster.nodes().into_iter().filter(|n| n.alive && n.node_id != app.settings.node_id) {
        let Ok(response) = app.cluster.client.get(format!("{}/api/cluster/logview?messageId={query}", node.http_url)).send().await else { continue };
        if response.status().is_success()
            && let Ok(body) = response.bytes().await
            && body.len() > 4
        {
            return Some(body.to_vec());
        }
    }
    None
}
