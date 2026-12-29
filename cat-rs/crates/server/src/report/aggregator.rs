use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet, btree_map::Entry},
};

use cat_protocol::{Kind, Message, MessageTree, normalize_url, parse_batch};

use std::sync::Arc;

use super::detail::{self, Issues, Tp, Tuning};
use super::extended::{Extended, LinkItem, Links, SeriesItem, absorb_links, absorb_series, is_exception, link_items, minute_of, series_items};
use super::model::*;

type Named = BTreeMap<String, BTreeMap<String, NamedStat>>;

#[derive(Default)]
pub struct HourState {
    pub ips: BTreeSet<String>,
    pub transactions: Named,
    pub events: Named,
    pub problems: BTreeMap<(String, String, String), (u64, Vec<String>)>,
    pub heartbeats: BTreeMap<String, HeartbeatItem>,
    /// 键是名称和标签。
    pub metrics: BTreeMap<(String, String), MetricStat>,
    pub extra: Extended,
    minute: u32,
    /// 按机器分开统计的 Transaction、Event、Problem，只在小时的总状态下有内容。
    pub machines: BTreeMap<String, HourState>,
    nested: bool,
    pub issues: Issues,
    pub tp: Tp,
    tuning: Arc<Tuning>,
}

#[derive(Default, serde::Serialize, serde::Deserialize)]
struct MachineSeries {
    ip: String,
    group: String,
    #[serde(rename = "type")]
    kind: String,
    name: String,
    points: BTreeMap<u32, super::extended::Point>,
}

fn clip(s: &str) -> &str {
    s.char_indices().nth(256).map_or(s, |(i, _)| &s[..i])
}

/// 返回 `(kind, 次数, 总和, 标签)`。标签里可能有逗号，所以最多拆成三段。格式不对时返回 `None`。
fn parse_metric<'m>(m: &'m Message<'_>) -> Option<(&'static str, u64, f64, &'m str)> {
    let mut parts = m.data.splitn(3, ',');
    let first = parts.next()?;
    let count = || first.trim().parse::<u64>().ok();
    let sum = |text: &str| text.trim().parse::<i64>().ok().map(|v| v as f64);
    match m.status.as_ref() {
        "C" => Some(("count", count()?, 0.0, "")),
        "S,C" => Some(("duration", count()?, sum(parts.next()?)?, "")),
        "T" => Some(("duration", 1, sum(first)?, "")),
        "L" => Some(("latest", count()?, 0.0, "")),
        "TC" => Some(("count", count()?, 0.0, parts.nth(1)?)),
        "TD" => Some(("duration", count()?, sum(parts.next()?)?, parts.next()?)),
        _ => None,
    }
}

fn named<'m>(map: &'m mut Named, (types, most): (usize, usize), kind: &str, name: &str) -> &'m mut NamedStat {
    let kind = if map.contains_key(kind) || map.len() < types { kind } else { OTHERS };
    if !map.contains_key(kind) {
        map.insert(kind.to_owned(), BTreeMap::new());
    }
    let names = map.get_mut(kind).expect("just inserted");
    let name = if names.contains_key(name) || names.len() < most { name } else { OTHERS };
    if !names.contains_key(name) {
        names.insert(name.to_owned(), NamedStat::default());
    }
    names.get_mut(name).expect("just inserted")
}

impl HourState {
    pub fn tune(&mut self, tuning: &Arc<Tuning>) {
        if !Arc::ptr_eq(&self.tuning, tuning) {
            self.extra.max_links = tuning.limits.max_links;
            self.extra.max_series = tuning.limits.max_series;
            self.tuning = tuning.clone();
        }
    }

    pub fn apply(&mut self, tree: &MessageTree<'_>, long_ms: u64) {
        let tuning = self.tuning.clone();
        let cap = (tuning.limits.max_types, tuning.limits.max_names);
        let thread = detail::thread_of(tree);
        if !self.nested {
            self.extra.apply(tree);
            if !tree.ip.is_empty()
                && tree.messages.iter().any(|m| matches!(m.kind, Kind::Transaction | Kind::Event))
                && let Some(machine) = self.machine(&tree.ip)
            {
                machine.tune(&tuning);
                machine.apply(tree, long_ms);
            }
        }
        if !tree.ip.is_empty() && self.ips.len() < MAX_IPS {
            self.ips.insert(tree.ip.clone().into_owned());
        }
        let id = tree.message_id.as_ref();
        let last_child = tree.messages.iter().rev().find(|m| m.depth == 1);
        let is = |m: Option<&Message>, t: &str, n: &str| m.is_some_and(|m| m.kind == Kind::Event && m.mtype == t && m.name == n);
        let truncated = is(last_child, "RemoteCall", "Next");
        let total_us = if is(last_child, "TruncatedTransaction", "TotalDuration") { last_child.and_then(|m| m.data.parse::<u64>().ok()) } else { None };
        for (index, m) in tree.messages.iter().enumerate() {
            let success = m.status == "0";
            let (kind, name) = (clip(&m.mtype), clip(&m.name));
            if m.kind == Kind::Transaction && tuning.discards(kind, name) {
                continue;
            }
            self.minute = minute_of(m.timestamp_ms);
            self.sample_series(m, kind, name, index == 0 && truncated, if index == 0 { total_us } else { None });
            match m.kind {
                Kind::Transaction => {
                    let name = if m.mtype == "URL" { normalize_url(name) } else { Cow::Borrowed(name) };
                    if let Some(b) = parse_batch(m.kind, &m.data) {
                        let stat = named(&mut self.transactions, cap, kind, &name);
                        stat.note_batch(&b);
                        stat.add_batch(&b);
                        self.problem("failure", kind, &name, b.fail, None);
                        self.issue("failure", kind, &name, 0, thread, b.fail, "");
                        let tp = !self.nested && tuning.tp_types.iter().any(|t| t == kind);
                        for (d, n) in &b.durations {
                            if tp {
                                detail::add_tp(&mut self.tp, tuning.limits.max_problems, kind, &name, self.minute, *d, *n);
                            }
                            if let Some((long, tier)) = tuning.tier(kind, u64::from(*d)) {
                                self.issue(long, kind, &name, tier, thread, *n, "");
                            }
                        }
                        self.problem("long", kind, &name, b.durations.iter().filter(|(d, _)| u64::from(*d) >= long_ms).map(|(_, n)| n).sum(), None);
                        continue;
                    }
                    if index == 0 && truncated {
                        continue;
                    }
                    let duration_us = if index == 0 { total_us.unwrap_or(m.duration_us) } else { m.duration_us };
                    let stat = named(&mut self.transactions, cap, kind, &name);
                    stat.note(&m.status, Some(duration_us), id);
                    stat.add_transaction(success, duration_us, id);
                    if !self.nested && tuning.tp_types.iter().any(|t| t == kind) {
                        detail::add_tp(&mut self.tp, tuning.limits.max_problems, kind, &name, self.minute, detail::tp_bucket(duration_us), 1);
                    }
                    if !success {
                        self.problem("failure", kind, &name, 1, Some(id));
                        self.issue("failure", kind, &name, 0, thread, 1, id);
                    }
                    if let Some((long, tier)) = tuning.tier(kind, duration_us / 1000) {
                        self.issue(long, kind, &name, tier, thread, 1, id);
                    }
                    self.problem("long", kind, &name, u64::from(duration_us / 1000 >= long_ms), Some(id));
                }
                Kind::Event => {
                    if let Some(b) = parse_batch(m.kind, &m.data) {
                        let stat = named(&mut self.events, cap, kind, name);
                        stat.note_batch(&b);
                        stat.add_batch(&b);
                        self.problem(kind, kind, name, b.fail, None);
                        self.issue(kind, kind, name, 0, thread, b.fail, "");
                        continue;
                    }
                    let stat = named(&mut self.events, cap, kind, name);
                    if !success {
                        stat.note(&m.status, None, id);
                    }
                    stat.add_event(success, id);
                    if !success || kind == "Exception" || kind == "Error" {
                        self.problem(kind, kind, name, 1, Some(id));
                        self.issue(kind, kind, name, 0, thread, 1, id);
                    }
                }
                Kind::Heartbeat | Kind::Metric if self.nested => {}
                Kind::Heartbeat => {
                    let ip = if tree.ip.is_empty() { "unknown" } else { &tree.ip };
                    self.extra.heartbeat(ip, self.minute, &m.data);
                    if m.mtype.eq_ignore_ascii_case("heartbeat") {
                        // 原版把每台机器的心跳记进问题明细，方便按分钟找到心跳的 Logview。
                        let sample = [id.to_owned()];
                        detail::issue(&mut self.issues, tuning.limits.max_problems, "heartbeat", ip).add(0, thread, Some(self.minute), 1, &sample);
                        let minute = Some(self.minute);
                        if let Some(machine) = self.machine(ip) {
                            detail::issue(&mut machine.issues, tuning.limits.max_problems, "heartbeat", ip).add(0, thread, minute, 1, &sample);
                        }
                    }
                    if self.heartbeats.get(ip).is_some_and(|h| h.timestamp > m.timestamp_ms) || (!self.heartbeats.contains_key(ip) && self.heartbeats.len() >= MAX_IPS) {
                        continue;
                    }
                    self.heartbeats.insert(
                        ip.to_owned(),
                        HeartbeatItem {
                            ip: ip.to_owned(),
                            kind: m.mtype.clone().into_owned(),
                            name: m.name.clone().into_owned(),
                            timestamp: m.timestamp_ms,
                            data: m.data.clone().into_owned(),
                        },
                    );
                }
                Kind::Metric => {
                    if let Some((kind, count, sum, tags)) = parse_metric(m) {
                        self.metric(name, tags, kind, count, sum, true);
                        let gauge = kind == "latest";
                        let p = if gauge { [1.0, 0.0, count as f64] } else { [count as f64, 0.0, sum] };
                        self.extra.point("business", tags, name, self.minute, p, gauge);
                    }
                }
                Kind::Trace => {}
            }
        }
    }

    fn machine(&mut self, ip: &str) -> Option<&mut HourState> {
        if !self.machines.contains_key(ip) {
            if self.machines.len() >= self.tuning.limits.max_machines {
                return None;
            }
            self.machines.insert(ip.to_owned(), HourState { nested: true, ..Default::default() });
        }
        self.machines.get_mut(ip)
    }

    /// 合并已有数据时不受上限约束。
    fn machine_mut(&mut self, ip: &str) -> &mut HourState {
        self.machines.entry(ip.to_owned()).or_insert_with(|| HourState { nested: true, ..Default::default() })
    }

    /// 只保留这些机器的汇总。
    pub fn only(&self, machines: &[String], kind: ReportKind) -> HourState {
        let mut part = HourState::default();
        if kind == ReportKind::Heartbeat {
            part.heartbeats = self.heartbeats.iter().filter(|(m, _)| machines.contains(m)).map(|(m, h)| (m.clone(), h.clone())).collect();
        }
        for m in machines.iter().filter_map(|m| self.machines.get(m)) {
            let _ = part.absorb(kind, &m.content(kind, "", "", true).to_string());
        }
        part.ips.clone_from(&self.ips);
        part
    }

    fn sample_series(&mut self, m: &Message<'_>, kind: &str, name: &str, skip: bool, total_us: Option<u64>) {
        let (group, total) = match m.kind {
            Kind::Transaction if !skip => ("transaction", "transactionType"),
            Kind::Event => ("event", "eventType"),
            _ => return,
        };
        let p = if let Some(b) = parse_batch(m.kind, &m.data) {
            [b.count as f64, b.fail as f64, b.sum_ms as f64]
        } else {
            [1.0, if m.status == "0" { 0.0 } else { 1.0 }, total_us.unwrap_or(m.duration_us) as f64 / 1000.0]
        };
        let name = if m.kind == Kind::Transaction && m.mtype == "URL" { normalize_url(name) } else { Cow::Borrowed(name) };
        self.extra.point(total, kind, "", self.minute, p, false);
        if m.kind == Kind::Event && is_exception(kind) {
            self.extra.point("error", "", "", self.minute, [p[0], 0.0, 0.0], false);
        }
        if !self.nested
            && let Some(long) = detail::long_kind(kind).filter(|_| m.kind == Kind::Transaction)
        {
            self.extra.point("health", &long[5..], "", self.minute, p, false);
        }
        self.extra.point(group, kind, &name, self.minute, p, false);
    }

    pub fn links(&self, kind: ReportKind) -> &Links {
        match kind {
            ReportKind::Cross => &self.extra.cross,
            ReportKind::Dependency => &self.extra.dependency,
            ReportKind::Matrix => &self.extra.matrix,
            _ => &self.extra.storage,
        }
    }

    fn problem(&mut self, status: &str, kind: &str, name: &str, count: u64, id: Option<&str>) {
        self.add_problem(status, kind, name, count, id, true);
    }

    #[expect(clippy::too_many_arguments)]
    fn issue(&mut self, status: &str, kind: &str, name: &str, tier: u64, thread: &str, count: u64, id: &str) {
        if count == 0 {
            return;
        }
        let category = detail::problem_kind(status, kind);
        if tier > 0 {
            self.extra.point("problem", category, name, self.minute, [count as f64, 0.0, 0.0], false);
        }
        let sample = [id.to_owned()];
        detail::issue(&mut self.issues, self.tuning.limits.max_problems, category, name).add(tier, thread, Some(self.minute), count, &sample);
    }

    fn add_problem(&mut self, status: &str, kind: &str, name: &str, count: u64, id: Option<&str>, recording: bool) {
        if count == 0 {
            return;
        }
        let mut key = (status.to_owned(), kind.to_owned(), name.to_owned());
        if recording && !self.problems.contains_key(&key) && self.problems.len() >= self.tuning.limits.max_problems {
            key = (OTHERS.into(), OTHERS.into(), OTHERS.into());
        }
        if recording {
            self.extra.point("problem", &key.0, &key.2, self.minute, [count as f64, 0.0, 0.0], false);
        }
        let (total, ids) = self.problems.entry(key).or_default();
        *total += count;
        if let Some(id) = id
            && !id.is_empty()
            && ids.len() < MAX_SAMPLES
            && !ids.iter().any(|x| x == id)
        {
            ids.push(id.to_owned());
        }
    }

    /// `newer` 为 `false` 表示来自数据库，这时不覆盖内存里的最新值。
    fn metric(&mut self, name: &str, tags: &str, kind: &str, count: u64, sum: f64, newer: bool) {
        let mut key = (name.to_owned(), tags.to_owned());
        if newer && !self.metrics.contains_key(&key) && self.metrics.len() >= self.tuning.limits.max_metrics {
            key = (OTHERS.into(), String::new());
        }
        match self.metrics.entry(key) {
            Entry::Vacant(entry) => {
                entry.insert(MetricStat { kind: kind.into(), count, sum });
            }
            Entry::Occupied(entry) if newer || kind != "latest" => entry.into_mut().add(kind, count, sum),
            Entry::Occupied(_) => {}
        }
    }

    fn named_items(map: &Named, internal: bool) -> Vec<NamedItem> {
        map.iter()
            .flat_map(|(t, names)| {
                names.iter().map(move |(n, s)| {
                    let mut item = s.to_item(t, n);
                    if !internal {
                        item.sum_us = None;
                        item.durations.clear();
                        item.detail = None;
                    }
                    item
                })
            })
            .collect()
    }

    /// `internal = true` 生成入库内容（带 `sumUs`、`durations`，可无损合并）；`false` 生成接口 `data`。
    pub fn content(&self, kind: ReportKind, domain: &str, period: &str, internal: bool) -> serde_json::Value {
        let mut value = self.summary(kind, domain, period, internal);
        if internal && !self.machines.is_empty() && matches!(kind, ReportKind::Transaction | ReportKind::Event | ReportKind::Problem) {
            let machines: serde_json::Map<String, serde_json::Value> =
                self.machines.iter().map(|(ip, machine)| (ip.clone(), machine.summary(kind, domain, period, true)["items"].take())).collect();
            value["machines"] = machines.into();
        }
        let json = |empty: bool, f: &dyn Fn() -> serde_json::Value| (internal && !empty).then(f);
        if kind == ReportKind::Problem
            && let Some(v) = json(self.issues.is_empty(), &|| serde_json::json!(detail::issue_items(&self.issues)))
        {
            value["issues"] = v;
            let per: BTreeMap<_, _> = self.machines.iter().filter(|(_, m)| !m.issues.is_empty()).map(|(ip, m)| (ip, detail::issue_items(&m.issues))).collect();
            if !per.is_empty() {
                value["machineIssues"] = serde_json::json!(per);
            }
        }
        if kind == ReportKind::Series
            && let Some(v) = json(self.tp.is_empty(), &|| serde_json::json!(detail::tp_items(&self.tp)))
        {
            value["tp"] = v;
        }
        value
    }

    fn summary(&self, kind: ReportKind, domain: &str, period: &str, internal: bool) -> serde_json::Value {
        fn wrap<T: serde::Serialize>(s: &HourState, domain: &str, period: &str, items: Vec<T>) -> serde_json::Value {
            serde_json::to_value(ReportContent { domain: domain.into(), period: period.into(), ips: s.ips.clone(), items })
                .expect("report content is always serializable")
        }
        match kind {
            ReportKind::Transaction => wrap(self, domain, period, Self::named_items(&self.transactions, internal)),
            ReportKind::Event => wrap(self, domain, period, Self::named_items(&self.events, internal)),
            ReportKind::Problem => {
                let mut items: Vec<_> = self
                    .problems
                    .iter()
                    .map(|((s, t, n), (count, ids))| ProblemItem { status: s.clone(), kind: t.clone(), name: n.clone(), count: *count, message_ids: ids.clone() })
                    .collect();
                items.sort_by_key(|i| std::cmp::Reverse(i.count));
                wrap(self, domain, period, items)
            }
            ReportKind::Heartbeat => wrap(self, domain, period, self.heartbeats.values().cloned().collect()),
            ReportKind::Series | ReportKind::State => wrap(self, domain, period, series_items(&self.extra.series)),
            ReportKind::MachineSeries => {
                // 每台机器的曲线带上 `ip`，合并到同一个列表。
                let items: Vec<_> = self
                    .machines
                    .iter()
                    .flat_map(|(ip, m)| {
                        series_items(&m.extra.series).into_iter().map(move |i| MachineSeries {
                            ip: ip.clone(),
                            group: i.group,
                            kind: i.kind,
                            name: i.name,
                            points: i.points,
                        })
                    })
                    .collect();
                wrap(self, domain, period, items)
            }
            ReportKind::Cross | ReportKind::Dependency | ReportKind::Matrix | ReportKind::Storage => wrap(self, domain, period, link_items(self.links(kind), internal)),
            ReportKind::Business => wrap(self, domain, period, self.metrics.iter().map(|((name, tags), stat)| stat.to_item(name, tags)).collect()),
        }
    }

    /// 把数据库里已有的一行合并进来。解析失败时不修改自身。
    pub fn absorb(&mut self, kind: ReportKind, json: &str) -> serde_json::Result<()> {
        let ips = match kind {
            ReportKind::Transaction | ReportKind::Event => {
                let content: ReportContent<NamedItem> = serde_json::from_str(json)?;
                let map = if kind == ReportKind::Transaction { &mut self.transactions } else { &mut self.events };
                for i in &content.items {
                    named(map, (usize::MAX, usize::MAX), &i.kind, &i.name).merge(&NamedStat::from_item(i));
                }
                content.ips
            }
            ReportKind::Problem => {
                let content: ReportContent<ProblemItem> = serde_json::from_str(json)?;
                for i in &content.items {
                    self.add_problem(&i.status, &i.kind, &i.name, i.count, None, false);
                    if let Some((_, ids)) = self.problems.get_mut(&(i.status.clone(), i.kind.clone(), i.name.clone())) {
                        for id in &i.message_ids {
                            if ids.len() < MAX_SAMPLES && !ids.contains(id) {
                                ids.push(id.clone());
                            }
                        }
                    }
                }
                content.ips
            }
            ReportKind::Heartbeat => {
                let content: ReportContent<HeartbeatItem> = serde_json::from_str(json)?;
                for i in content.items {
                    if self.heartbeats.get(&i.ip).is_none_or(|h| h.timestamp < i.timestamp) {
                        self.heartbeats.insert(i.ip.clone(), i);
                    }
                }
                content.ips
            }
            ReportKind::Series | ReportKind::State => {
                let content: ReportContent<SeriesItem> = serde_json::from_str(json)?;
                absorb_series(&mut self.extra.series, content.items);
                content.ips
            }
            ReportKind::MachineSeries => {
                let content: ReportContent<MachineSeries> = serde_json::from_str(json)?;
                for MachineSeries { ip, group, kind, name, points } in content.items {
                    let item = SeriesItem { group, kind, name, gauge: false, points };
                    absorb_series(&mut self.machine_mut(&ip).extra.series, vec![item]);
                }
                content.ips
            }
            ReportKind::Cross | ReportKind::Dependency | ReportKind::Matrix | ReportKind::Storage => {
                let content: ReportContent<LinkItem> = serde_json::from_str(json)?;
                let links = match kind {
                    ReportKind::Cross => &mut self.extra.cross,
                    ReportKind::Dependency => &mut self.extra.dependency,
                    ReportKind::Matrix => &mut self.extra.matrix,
                    _ => &mut self.extra.storage,
                };
                absorb_links(links, &content.items);
                content.ips
            }
            ReportKind::Business => {
                let content: ReportContent<MetricItem> = serde_json::from_str(json)?;
                for i in &content.items {
                    self.metric(&i.name, &i.tags, &i.kind, i.count, i.sum, false);
                }
                content.ips
            }
        };
        self.ips.extend(ips);
        if matches!(kind, ReportKind::Problem | ReportKind::Series) && (json.contains("\"issues\"") || json.contains("\"tp\"")) {
            #[derive(serde::Deserialize, Default)]
            #[serde(default, rename_all = "camelCase")]
            struct More {
                issues: Vec<detail::IssueItem>,
                machine_issues: BTreeMap<String, Vec<detail::IssueItem>>,
                tp: Vec<detail::TpItem>,
            }
            let more: More = serde_json::from_str(json)?;
            detail::absorb_issues(&mut self.issues, more.issues);
            detail::absorb_tp(&mut self.tp, more.tp);
            for (ip, issues) in more.machine_issues {
                detail::absorb_issues(&mut self.machine_mut(&ip).issues, issues);
            }
        }
        if !self.nested && matches!(kind, ReportKind::Transaction | ReportKind::Event | ReportKind::Problem) {
            #[derive(serde::Deserialize)]
            struct Machines {
                #[serde(default)]
                machines: BTreeMap<String, serde_json::Value>,
            }
            for (ip, items) in serde_json::from_str::<Machines>(json)?.machines {
                self.machine_mut(&ip).absorb(kind, &serde_json::json!({ "items": items }).to_string())?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cat_protocol::{Batch, decode, duration_bucket};
    use serde_json::{Value, json};

    fn frame(name: &str) -> Vec<u8> {
        let path = format!("{}/../protocol/tests/fixtures/{name}.hex", env!("CARGO_MANIFEST_DIR"));
        let text = std::fs::read_to_string(path).unwrap();
        text.trim().as_bytes().chunks(2).skip(4).map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap()).collect()
    }

    fn state_of(samples: &[&str]) -> HourState {
        let mut state = HourState::default();
        for name in samples {
            state.apply(&decode(&frame(name), chrono_tz::Asia::Shanghai).unwrap(), 1000);
        }
        state
    }

    fn message<'a>(kind: Kind, depth: u32, mtype: &'a str, name: &'a str, status: &'a str, data: &'a str, duration_us: u64) -> Message<'a> {
        Message { kind, depth, timestamp_ms: 1_798_164_166_000, mtype: mtype.into(), name: name.into(), status: status.into(), data: data.into(), duration_us }
    }

    fn tree(messages: Vec<Message<'_>>) -> MessageTree<'_> {
        MessageTree { domain: "app".into(), ip: "10.0.0.1".into(), message_id: "app-0a000001-499490-1".into(), messages, ..Default::default() }
    }

    fn problem_key(status: &str, kind: &str, name: &str) -> (String, String, String) {
        (status.into(), kind.into(), name.into())
    }

    fn items(state: &HourState, kind: ReportKind) -> Vec<Value> {
        state.content(kind, "app", "2026-12-25T10:00", false)["items"].as_array().unwrap().clone()
    }

    #[test]
    fn event_batch_counts_every_event() {
        let state = state_of(&["java-event-batch"]);
        let stat = &state.events["Biz"]["standalone"];
        assert_eq!((stat.count, stat.fail, stat.sample.as_str()), (57, 3, ""));
        assert_eq!(state.problems, BTreeMap::from([(problem_key("Biz", "Biz", "standalone"), (3, vec![]))]));
    }

    #[test]
    fn transaction_batch_counts_every_transaction() {
        let state = state_of(&["py-tx-batch", "java-tx-batch"]);
        let stat = &state.transactions["S"]["t"];
        assert_eq!((stat.count, stat.fail, stat.sum_us), (900, 10, 3000));
        assert_eq!(stat.durations, BTreeMap::from([(1, 900)]));
        assert_eq!(state.problems, BTreeMap::from([(problem_key("failure", "S", "t"), (10, vec![]))]));
        let urls: Vec<_> = state.transactions["URL"].iter().map(|(name, stat)| (name.as_str(), stat.count)).collect();
        assert_eq!(urls, [("/x0", 200), ("/x1", 200), ("/x2", 200), ("/x3", 200), ("/x4", 100)]);
    }

    #[test]
    fn failed_transaction_keeps_its_sample() {
        let state = state_of(&["java-sql-root"]);
        let item = &items(&state, ReportKind::Transaction)[0];
        assert_eq!(
            *item,
            json!({"type": "SQL", "name": "root.q0", "count": 1, "failCount": 1, "failPercent": 100.0, "min": 0, "max": 0, "avg": 0.01, "sum": 0,
                "sampleMessageId": "java-demo-ac1e0002-499490-2", "line95": 1, "line99": 1})
        );
        assert_eq!(state.problems[&problem_key("failure", "SQL", "root.q0")], (1, vec!["java-demo-ac1e0002-499490-2".to_owned()]));
    }

    #[test]
    fn python_tree_reports_durations_and_failed_events() {
        let state = state_of(&["py-t1"]);
        let stat = &state.transactions["Trans"]["T1"];
        assert_eq!((stat.min_ms, stat.max_ms, stat.sum_us), (Some(12), 12, 12_000));
        assert_eq!((state.events["Event"]["E1"].fail, state.events["Event"]["E2"].fail), (0, 1));
        assert_eq!(state.problems.keys().collect::<Vec<_>>(), [&problem_key("Event", "Event", "E2")]);
    }

    #[test]
    fn truncated_root_is_counted_once() {
        let mut state = HourState::default();
        state.apply(
            &tree(vec![
                message(Kind::Transaction, 0, "T", "big", "0", "", 5_000_000),
                message(Kind::Event, 1, "Loop", "e", "0", "", 0),
                message(Kind::Event, 1, "RemoteCall", "Next", "0", "app-0a000001-499490-2", 0),
            ]),
            1000,
        );
        assert!(state.transactions.is_empty() && state.problems.is_empty());
        assert_eq!(state.events["Loop"]["e"].count, 1);
        state.apply(
            &tree(vec![
                message(Kind::Transaction, 0, "T", "big", "0", "", 5_000_000),
                message(Kind::Event, 1, "TruncatedTransaction", "TotalDuration", "0", "90000000", 0),
            ]),
            1000,
        );
        let stat = &state.transactions["T"]["big"];
        assert_eq!((stat.count, stat.sum_us), (1, 90_000_000));
        assert_eq!(state.problems[&problem_key("long", "T", "big")].0, 1);
    }

    #[test]
    fn long_and_failed_transactions_are_separate_problems() {
        let mut state = HourState::default();
        state.apply(&tree(vec![message(Kind::Transaction, 0, "Call", "slow", "ERR", "", 1_000_000), message(Kind::Event, 1, "Exception", "Boom", "0", "", 0)]), 1000);
        state.apply(&tree(vec![message(Kind::Transaction, 0, "Call", "slow", "0", "@10;0;9000;900,7|1000,2|3400,1", 0)]), 1000);
        let counts: Vec<_> = state.problems.iter().map(|(key, (count, _))| (key.0.as_str(), *count)).collect();
        assert_eq!(counts, [("Exception", 1), ("failure", 1), ("long", 4)]);
    }

    #[test]
    fn url_numbers_are_normalized() {
        let mut state = HourState::default();
        state.apply(&tree(vec![message(Kind::Transaction, 0, "URL", "/order/12345/pay", "0", "", 0)]), 1000);
        state.apply(&tree(vec![message(Kind::Transaction, 0, "Task", "/order/12345/pay", "0", "", 0)]), 1000);
        assert!(state.transactions["URL"].contains_key("/order/{num}/pay"));
        assert!(state.transactions["Task"].contains_key("/order/12345/pay"));
    }

    #[test]
    fn names_types_and_problems_are_capped() {
        let mut state = HourState::default();
        let long_name = "名".repeat(300);
        for i in 0..600 {
            state.apply(&tree(vec![message(Kind::Event, 0, "E", &format!("n{i}"), "0", "", 0)]), 1000);
        }
        assert_eq!(state.events["E"].len(), MAX_NAMES + 1);
        assert_eq!(state.events["E"].values().map(|s| s.count).sum::<u64>(), 600);
        assert_eq!(state.events["E"][OTHERS].count, 100);
        for i in 0..150 {
            state.apply(&tree(vec![message(Kind::Transaction, 0, &format!("t{i}"), &long_name, "0", "", 0)]), 1000);
        }
        assert_eq!(state.transactions.len(), MAX_TYPES + 1);
        assert_eq!(state.transactions["t0"].keys().next().unwrap().chars().count(), 256);
        for i in 0..1100 {
            state.apply(&tree(vec![message(Kind::Event, 0, "P", &format!("n{i}"), "bad", "", 0)]), 1000);
            state.problem("failure", "T", &format!("n{i}"), 1, None);
        }
        assert_eq!(state.problems.len(), MAX_PROBLEMS + 1);
        assert_eq!(state.problems.values().map(|(count, _)| count).sum::<u64>(), 2200);
    }

    #[test]
    fn problem_keeps_twenty_distinct_messages() {
        let mut state = HourState::default();
        for i in 0..30 {
            for _ in 0..2 {
                state.problem("failure", "T", "n", 1, Some(&format!("id-{i}")));
            }
        }
        let (count, ids) = &state.problems[&problem_key("failure", "T", "n")];
        assert_eq!((*count, ids.len()), (60, MAX_SAMPLES));
    }

    #[test]
    fn newest_heartbeat_wins() {
        let mut state = HourState::default();
        for (timestamp_ms, data) in [(200, "new"), (100, "old")] {
            state.apply(&tree(vec![Message { timestamp_ms, ..message(Kind::Heartbeat, 0, "Heartbeat", "h", "0", data, 0) }]), 1000);
        }
        assert_eq!(state.heartbeats["10.0.0.1"].data, "new");
        state.absorb(ReportKind::Heartbeat, r#"{"items":[{"ip":"10.0.0.1","timestamp":150,"data":"older"},{"ip":"10.0.0.2","timestamp":1}]}"#).unwrap();
        assert_eq!(state.heartbeats["10.0.0.1"].data, "new");
        assert_eq!(state.heartbeats.len(), 2);
    }

    fn busy_state() -> HourState {
        let mut state =
            state_of(&["java-sql-root", "java-event-batch", "java-tx-batch", "java-trace", "py-t1", "py-metric", "py-tx-batch", "pt1-t1", "pt1-tab", "pt1-atomic"]);
        state.apply(
            &tree(vec![
                message(Kind::Heartbeat, 0, "Heartbeat", "h", "0", "<status/>", 0),
                message(Kind::Transaction, 0, "T", "slow", "ERR", "", 3_456_789),
                message(Kind::Transaction, 0, "T", "count-only", "0", "@5;1;70;", 0),
            ]),
            1000,
        );
        state
    }

    #[test]
    fn stored_content_round_trips() {
        let state = busy_state();
        let mut restored = HourState::default();
        for kind in ReportKind::ALL {
            restored.absorb(kind, &state.content(kind, "app", "2026-12-25T10:00", true).to_string()).unwrap();
        }
        for kind in ReportKind::ALL {
            for internal in [true, false] {
                assert_eq!(restored.content(kind, "app", "2026-12-25T10:00", internal), state.content(kind, "app", "2026-12-25T10:00", internal));
            }
        }
        assert_eq!(restored.transactions, state.transactions);
        assert_eq!(restored.events, state.events);
        assert_eq!(restored.metrics, state.metrics);
        assert!(!restored.metrics.is_empty());
    }

    #[test]
    fn absorbing_adds_to_what_is_in_memory() {
        let mut state = busy_state();
        let stored = busy_state().content(ReportKind::Transaction, "app", "2026-12-25T10:00", true).to_string();
        state.absorb(ReportKind::Transaction, &stored).unwrap();
        let (once, twice) = (&busy_state().transactions["T"]["slow"], &state.transactions["T"]["slow"]);
        assert_eq!((twice.count, twice.fail, twice.sum_us), (once.count * 2, once.fail * 2, once.sum_us * 2));
        assert_eq!((twice.min_ms, twice.max_ms, &twice.sample), (once.min_ms, once.max_ms, &once.sample));
        assert_eq!(twice.durations, BTreeMap::from([(3000, 2)]));
    }

    #[test]
    fn placeholder_minimum_does_not_leak_into_the_merge() {
        let mut stored = HourState::default();
        stored.apply(&tree(vec![message(Kind::Transaction, 0, "T", "n", "0", "@5;0;70;", 0)]), 1000);
        let mut state = HourState::default();
        state.apply(&tree(vec![message(Kind::Transaction, 0, "T", "n", "0", "", 12_000)]), 1000);
        state.absorb(ReportKind::Transaction, &stored.content(ReportKind::Transaction, "app", "p", true).to_string()).unwrap();
        assert_eq!((state.transactions["T"]["n"].count, state.transactions["T"]["n"].min_ms), (6, Some(12)));
    }

    #[test]
    fn java_rows_are_absorbed() {
        let mut state = HourState::default();
        let row = r#"{"domain":"app","period":"2026-12-25T10:00","ips":["10.0.0.9"],"items":[{"type":"URL","name":"/x","count":3,"failCount":1,"min":1,"max":5,"avg":2,"sum":8}]}"#;
        state.absorb(ReportKind::Transaction, row).unwrap();
        let stat = &state.transactions["URL"]["/x"];
        assert_eq!((stat.count, stat.fail, stat.sum_us, stat.min_ms, stat.max_ms), (3, 1, 8000, Some(1), 5));
        assert!(state.ips.contains("10.0.0.9"));
        assert!(state.absorb(ReportKind::Transaction, "{broken").is_err());
        assert_eq!(state.transactions["URL"]["/x"].count, 3);
    }

    fn metrics_of(state: &HourState) -> Vec<(&str, &str, &str, u64, f64)> {
        state.metrics.iter().map(|((name, tags), stat)| (name.as_str(), tags.as_str(), stat.kind.as_str(), stat.count, stat.sum)).collect()
    }

    fn add_metrics(state: &mut HourState, metrics: &[(&str, &str, &str)]) {
        for (name, status, data) in metrics {
            state.apply(&tree(vec![message(Kind::Metric, 0, "", name, status, data, 0)]), 1000);
        }
    }

    #[test]
    fn python_sample_reports_business_metrics() {
        let state = state_of(&["py-metric"]);
        assert_eq!(metrics_of(&state), [("m.count", "", "count", 10, 0.0), ("m.dur", "", "duration", 1, 152.0)]);
        assert_eq!(items(&state, ReportKind::Business)[1], json!({"name": "m.dur", "tags": "", "kind": "duration", "count": 1, "sum": 152.0, "avg": 152.0}));
    }

    #[test]
    fn every_metric_format_is_accumulated() {
        let mut state = HourState::default();
        add_metrics(
            &mut state,
            &[
                ("count", "C", "3"),
                ("count", "C", "4"),
                ("dur", "S,C", "2,30"),
                ("dur", "T", "20"),
                ("queue", "L", "8"),
                ("queue", "L", "5"),
                ("tag", "TC", "2,2,city=台北,x&ch=app"),
                ("tag", "TC", "1,1,city=台中"),
                ("tag", "TD", "2,7,city=台中"),
            ],
        );
        let expected = [
            ("count", "", "count", 7, 0.0),
            ("dur", "", "duration", 3, 50.0),
            ("queue", "", "latest", 5, 0.0),
            ("tag", "city=台中", "duration", 3, 7.0),
            ("tag", "city=台北,x&ch=app", "count", 2, 0.0),
        ];
        assert_eq!(metrics_of(&state), expected);
        assert_eq!(items(&state, ReportKind::Business)[1]["avg"], 50.0 / 3.0);
    }

    #[test]
    fn duration_wins_over_count_in_either_order() {
        for metrics in [[("m", "C", "2"), ("m", "S,C", "1,9")], [("m", "S,C", "1,9"), ("m", "C", "2")]] {
            let mut state = HourState::default();
            add_metrics(&mut state, &metrics);
            assert_eq!(metrics_of(&state), [("m", "", "duration", 3, 9.0)]);
            let mut stored = HourState::default();
            add_metrics(&mut stored, &metrics[..1]);
            let mut restarted = HourState::default();
            add_metrics(&mut restarted, &metrics[1..]);
            restarted.absorb(ReportKind::Business, &stored.content(ReportKind::Business, "app", "p", true).to_string()).unwrap();
            assert_eq!(restarted.metrics, state.metrics);
        }
    }

    #[test]
    fn malformed_metrics_are_ignored() {
        let mut state = HourState::default();
        let bad = [
            ("C", ""),
            ("C", "x"),
            ("C", "-1"),
            ("S,C", "1"),
            ("S,C", "1,NaN"),
            ("T", "inf"),
            ("L", "x"),
            ("TC", "1,1"),
            ("TD", "1,x,a=b"),
            ("TD", "1,1"),
            ("0", "1"),
            ("", "1"),
        ];
        add_metrics(&mut state, &bad.map(|(status, data)| ("m", status, data)));
        assert!(state.metrics.is_empty(), "{:?}", state.metrics);
    }

    #[test]
    fn metrics_are_capped() {
        let mut state = HourState::default();
        for i in 0..1100 {
            add_metrics(&mut state, &[(&format!("m{i}"), "TC", "2,2,a=b")]);
        }
        assert_eq!(state.metrics.len(), MAX_METRICS + 1);
        assert_eq!(state.metrics[&(OTHERS.to_owned(), String::new())].count, 200);
    }

    #[test]
    fn stored_latest_value_does_not_replace_a_newer_one() {
        let row = r#"{"items":[{"name":"queue","tags":"","kind":"latest","count":8,"sum":0.0,"avg":0.0},{"name":"m","tags":"a=b","kind":"count","count":4,"sum":0.0,"avg":0.0}]}"#;
        let mut state = HourState::default();
        state.absorb(ReportKind::Business, row).unwrap();
        assert_eq!(metrics_of(&state), [("m", "a=b", "count", 4, 0.0), ("queue", "", "latest", 8, 0.0)]);
        let mut state = HourState::default();
        add_metrics(&mut state, &[("queue", "L", "3"), ("m", "TC", "1,1,a=b")]);
        state.absorb(ReportKind::Business, row).unwrap();
        assert_eq!(metrics_of(&state), [("m", "a=b", "count", 5, 0.0), ("queue", "", "latest", 3, 0.0)]);
    }

    #[test]
    fn reports_are_sorted() {
        let mut state = HourState::default();
        for (kind, name, times) in [("b", "x", 1), ("a", "y", 3), ("a", "x", 2)] {
            for _ in 0..times {
                state.apply(&tree(vec![message(Kind::Transaction, 0, kind, name, "ERR", "", 0)]), 1000);
            }
        }
        let names = |kind| items(&state, kind).iter().map(|i| format!("{}/{}", i["type"].as_str().unwrap(), i["name"].as_str().unwrap())).collect::<Vec<_>>();
        assert_eq!(names(ReportKind::Transaction), ["a/x", "a/y", "b/x"]);
        assert_eq!(names(ReportKind::Problem), ["a/y", "a/x", "b/x"]);
    }

    /// C 客户端 2 秒以上按 200 毫秒分桶，服务端和 Java 客户端按 500 毫秒或 10 秒。两种桶都是向下取整，
    /// 混在一起时分位线只会偏低，且偏差小于服务端自己的桶宽。
    #[test]
    fn percentiles_survive_mixed_bucket_widths() {
        let c_bucket = |ms: u64| if ms < 2000 { duration_bucket(ms) } else { (ms - ms % 200) as u32 };
        let mut seed = 7u64;
        for (low, high, width) in [(2_000, 20_000, 500), (2_000, 6_000, 500), (20_000, 1_000_000, 10_000)] {
            for python_share in 0..=10 {
                let mut stat = NamedStat::default();
                let mut values = Vec::new();
                for _ in 0..1000 {
                    seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
                    let ms = low + (seed >> 33) % (high - low);
                    values.push(ms);
                    if (seed >> 20) % 10 < python_share {
                        stat.add_batch(&Batch { count: 1, fail: 0, sum_ms: ms, durations: vec![(c_bucket(ms), 1)] });
                    } else {
                        stat.add_transaction(true, ms * 1000, "");
                    }
                }
                values.sort_unstable();
                for (percent, exact) in [(95, values[949]), (99, values[989])] {
                    let line = u64::from(percentile(&stat.durations, percent));
                    assert!(line <= exact && exact - line < width, "p{percent} {line} vs {exact}");
                }
            }
        }
    }

    /// 不能把 C 客户端的桶再套一次服务端分桶：2500 毫秒先变成 2400，再变成 2000。
    #[test]
    fn client_buckets_are_kept_as_sent() {
        assert_eq!((duration_bucket(2500), duration_bucket(2400)), (2500, 2000));
        let mut stat = NamedStat::default();
        stat.add_batch(&Batch { count: 1, fail: 0, sum_ms: 2500, durations: vec![(2400, 1)] });
        assert_eq!(percentile(&stat.durations, 95), 2400);
    }
}
