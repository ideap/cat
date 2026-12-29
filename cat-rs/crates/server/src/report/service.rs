use std::collections::{BTreeSet, HashMap};
use std::hash::{BuildHasher, BuildHasherDefault, DefaultHasher};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use cat_protocol::MessageTree;
use chrono_tz::Tz;
use serde_json::Value;

use super::aggregator::HourState;
use super::model::ReportKind;
use crate::db::Database;
use crate::time::period_text;

const SHARDS: usize = 16;
const MAX_DOMAIN_CHARS: usize = 128;
const EVICT_IDLE: Duration = Duration::from_secs(600);

#[derive(Clone, PartialEq, Eq, Hash)]
pub struct StateKey {
    pub domain: String,
    pub hour: i64,
}

pub struct LiveHour {
    /// 移出后重新建立的同一个键会得到新的 `id`，用来识别读库期间状态已被替换。
    id: u64,
    state: HourState,
    /// 数据库里已有的内容是否已经合并进来。为 `false` 时绝不能写库，否则会抹掉旧数据。
    base_merged: bool,
    version: u64,
    flushed_version: u64,
    last_update: Instant,
}

/// 以“一个应用的一小时”为单位计数。
#[derive(Debug, Default, PartialEq, Eq)]
pub struct FlushStats {
    pub written: usize,
    pub failed: usize,
}

type Shard = HashMap<StateKey, LiveHour>;

pub struct ReportService {
    shards: Vec<Mutex<Shard>>,
    db: Arc<Database>,
    tz: Tz,
    next_id: AtomicU64,
}

/// 去掉首尾空白，空则 `unknown`，最多 128 个字符。截断后再去一次尾部空格，因为 MySQL 比较时忽略它。
pub fn normalize_domain(domain: &str) -> &str {
    let domain = domain.trim();
    let domain = domain.char_indices().nth(MAX_DOMAIN_CHARS).map_or(domain, |(end, _)| domain[..end].trim_end());
    if domain.is_empty() { "unknown" } else { domain }
}

impl ReportService {
    pub fn new(db: Arc<Database>, tz: Tz) -> Self {
        Self { shards: (0..SHARDS).map(|_| Mutex::default()).collect(), db, tz, next_id: AtomicU64::new(1) }
    }

    /// 某次更新 panic 后仍继续使用该分片，否则同一分片的其他应用会全部停止统计。
    fn shard(&self, domain: &str) -> MutexGuard<'_, Shard> {
        let index = BuildHasherDefault::<DefaultHasher>::default().hash_one(domain) as usize % SHARDS;
        self.shards[index].lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn all_shards(&self) -> impl Iterator<Item = MutexGuard<'_, Shard>> {
        self.shards.iter().map(|shard| shard.lock().unwrap_or_else(PoisonError::into_inner))
    }

    pub fn apply(&self, hour: i64, tree: &MessageTree<'_>, long_ms: u64) {
        let domain = normalize_domain(&tree.domain);
        let mut shard = self.shard(domain);
        let live = shard.entry(StateKey { domain: domain.to_owned(), hour }).or_insert_with(|| LiveHour {
            id: self.next_id.fetch_add(1, Ordering::Relaxed),
            state: HourState::default(),
            base_merged: false,
            version: 0,
            flushed_version: 0,
            last_update: Instant::now(),
        });
        live.state.apply(tree, long_ms);
        live.version += 1;
        live.last_update = Instant::now();
    }

    async fn ensure_base(&self, key: &StateKey) -> anyhow::Result<()> {
        loop {
            let id = match self.shard(&key.domain).get(key) {
                Some(live) if !live.base_merged => live.id,
                _ => return Ok(()),
            };
            let rows = self.db.load_reports(&key.domain, key.hour).await?;
            let mut shard = self.shard(&key.domain);
            let Some(live) = shard.get_mut(key) else { return Ok(()) };
            if live.id != id {
                continue;
            }
            if !live.base_merged {
                for (name, content) in &rows {
                    absorb(&mut live.state, key, name, content);
                }
                live.base_merged = true;
                live.version += 1;
            }
            return Ok(());
        }
    }

    /// 只能有一个调用者，否则较旧的内容可能后写入。中途取消是安全的，没写完的下次重写。
    pub async fn flush(&self) -> FlushStats {
        let dirty: Vec<StateKey> = self
            .all_shards()
            .flat_map(|shard| shard.iter().filter(|(_, live)| live.version != live.flushed_version).map(|(key, _)| key.clone()).collect::<Vec<_>>())
            .collect();
        let mut stats = FlushStats::default();
        for key in &dirty {
            match self.flush_one(key).await {
                Ok(()) => stats.written += 1,
                Err(error) => {
                    stats.failed += 1;
                    tracing::error!(domain = key.domain, period = period_text(key.hour, self.tz), "报表写库失败，下次重试: {error:#}");
                }
            }
        }
        stats
    }

    async fn flush_one(&self, key: &StateKey) -> anyhow::Result<()> {
        self.ensure_base(key).await?;
        let period = period_text(key.hour, self.tz);
        let (version, contents) = {
            let shard = self.shard(&key.domain);
            let Some(live) = shard.get(key) else { return Ok(()) };
            (live.version, ReportKind::ALL.map(|kind| (kind, live.state.content(kind, &key.domain, &period, true))))
        };
        let rows: Vec<_> = contents
            .into_iter()
            .filter(|(kind, content)| *kind == ReportKind::Transaction || content["items"].as_array().is_some_and(|items| !items.is_empty()))
            .map(|(kind, content)| (kind.as_str(), content.to_string()))
            .collect();
        self.db.save_reports(&key.domain, key.hour, &rows).await?;
        if let Some(live) = self.shard(&key.domain).get_mut(key) {
            live.flushed_version = version;
        }
        Ok(())
    }

    /// 移出已经结束、已写库、10 分钟没有更新的小时。必须和 `flush` 在同一个任务里调用。
    pub fn evict(&self, now_hour: i64) {
        self.evict_idle(now_hour, EVICT_IDLE);
    }

    fn evict_idle(&self, now_hour: i64, idle: Duration) {
        for mut shard in self.all_shards() {
            shard.retain(|key, live| key.hour >= now_hour || live.version != live.flushed_version || live.last_update.elapsed() < idle);
        }
    }

    /// 只有内存里没有这一小时、又读不到数据库时才返回错误。
    pub async fn query(&self, kind: ReportKind, domain: &str, hour: i64) -> anyhow::Result<Value> {
        let key = StateKey { domain: domain.to_owned(), hour };
        let period = period_text(hour, self.tz);
        if self.db.clustered() {
            return Ok(self.snapshot(kind, domain, hour).await?.content(kind, domain, &period, false));
        }
        if let Err(error) = self.ensure_base(&key).await {
            tracing::warn!(domain, period, "读取已入库的报表失败，只返回内存中的部分: {error:#}");
        }
        if let Some(live) = self.shard(domain).get(&key) {
            return Ok(live.state.content(kind, domain, &period, false));
        }
        let mut state = HourState::default();
        if let Some(content) = self.db.load_report(kind.as_str(), domain, hour).await? {
            absorb(&mut state, &key, kind.as_str(), &content);
        }
        Ok(state.content(kind, domain, &period, false))
    }

    pub fn db(&self) -> &Database {
        &self.db
    }

    pub fn tz(&self) -> Tz {
        self.tz
    }

    /// 一小时内某类报表的完整副本，集群中包含其他节点已落库的部分。
    pub async fn snapshot(&self, kind: ReportKind, domain: &str, hour: i64) -> anyhow::Result<HourState> {
        self.snapshot_of(&[kind], domain, hour).await
    }

    pub async fn snapshot_of(&self, kinds: &[ReportKind], domain: &str, hour: i64) -> anyhow::Result<HourState> {
        let key = StateKey { domain: domain.to_owned(), hour };
        if let Err(error) = self.ensure_base(&key).await {
            tracing::warn!(domain, "读取已入库的报表失败，只返回内存中的部分: {error:#}");
        }
        let live: Option<Vec<String>> = self.shard(domain).get(&key).map(|live| kinds.iter().map(|k| live.state.content(*k, domain, "", true).to_string()).collect());
        let mut state = HourState::default();
        for (i, kind) in kinds.iter().enumerate() {
            if let Some(live) = &live {
                absorb(&mut state, &key, kind.as_str(), &live[i]);
            }
            let parts = if live.is_none() {
                self.db.load_parts(kind.as_str(), domain, hour, true).await?
            } else if self.db.clustered() {
                self.db.load_parts(kind.as_str(), domain, hour, false).await.unwrap_or_else(|error| {
                    tracing::warn!(domain, "读取其他节点的报表失败: {error:#}");
                    Vec::new()
                })
            } else {
                Vec::new()
            };
            for part in parts {
                absorb(&mut state, &key, kind.as_str(), &part);
            }
        }
        Ok(state)
    }

    /// `[from, to)` 内有数据的小时，从新到旧。
    pub async fn hours_in(&self, kind: ReportKind, domain: &str, from: i64, to: i64) -> anyhow::Result<Vec<i64>> {
        let mut hours: BTreeSet<i64> = self.db.hours_in(kind.as_str(), domain, from, to).await?.into_iter().collect();
        hours.extend(self.shard(domain).keys().filter(|k| k.domain == domain && (from..to).contains(&k.hour)).map(|k| k.hour));
        Ok(hours.into_iter().rev().collect())
    }

    pub async fn domains_in(&self, from: i64, to: i64) -> Vec<String> {
        if to - from <= 1 {
            return self.domains(from).await;
        }
        let mut domains: BTreeSet<String> =
            self.all_shards().flat_map(|s| s.keys().filter(|k| (from..to).contains(&k.hour)).map(|k| k.domain.clone()).collect::<Vec<_>>()).collect();
        match self.db.domains_in(from, to).await {
            Ok(stored) => domains.extend(stored),
            Err(error) => tracing::warn!("读取已入库的应用列表失败: {error:#}"),
        }
        domains.into_iter().collect()
    }

    /// 内存与数据库的并集，按字典序。数据库不可用时只返回内存中的应用。
    pub async fn domains(&self, hour: i64) -> Vec<String> {
        let mut domains: BTreeSet<String> =
            self.all_shards().flat_map(|shard| shard.keys().filter(|key| key.hour == hour).map(|key| key.domain.clone()).collect::<Vec<_>>()).collect();
        match self.db.domains(hour).await {
            Ok(stored) => domains.extend(stored),
            Err(error) => tracing::warn!("读取已入库的应用列表失败: {error:#}"),
        }
        domains.into_iter().collect()
    }
}

/// 坏行只记错误并跳过，否则这个键永远写不进去。不认识的报表类型留给其他版本，不处理。
pub fn absorb(state: &mut HourState, key: &StateKey, name: &str, content: &str) {
    let Some(kind) = ReportKind::parse(name) else { return };
    if let Err(error) = state.absorb(kind, content) {
        tracing::error!(domain = key.domain, hour = key.hour, name, "已入库的报表无法解析，已跳过: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn domains_are_normalized() {
        assert_eq!((normalize_domain(" app\n"), normalize_domain(" \t"), normalize_domain("")), ("app", "unknown", "unknown"));
        assert_eq!(normalize_domain(&"名".repeat(200)), "名".repeat(128));
        assert_eq!(normalize_domain(&format!("{} b", "a".repeat(127))), "a".repeat(127));
    }

    #[tokio::test]
    async fn only_flushed_idle_past_hours_are_evicted() {
        let db = Arc::new(Database::connect_lazy("mysql://cat:cat@127.0.0.1:1/cat", Tz::UTC).unwrap());
        let reports = ReportService::new(db, Tz::UTC);
        for hour in [10, 11, 12] {
            reports.apply(hour, &MessageTree { domain: "app".into(), ..Default::default() }, 1000);
        }
        let hours = || {
            let mut hours: Vec<_> = reports.all_shards().flat_map(|shard| shard.keys().map(|key| key.hour).collect::<Vec<_>>()).collect();
            hours.sort();
            hours
        };
        reports.evict_idle(12, Duration::ZERO);
        assert_eq!(hours(), [10, 11, 12]);
        for (key, live) in reports.shard("app").iter_mut() {
            live.flushed_version = if key.hour == 11 { 0 } else { live.version };
        }
        reports.evict(12);
        assert_eq!(hours(), [10, 11, 12]);
        reports.evict_idle(12, Duration::ZERO);
        assert_eq!(hours(), [11, 12]);
    }
}
