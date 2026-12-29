//! Cross、Dependency、Matrix、Storage 和分钟曲线。埋点约定沿用原版 CAT 的 analyzer。
use std::collections::BTreeMap;

use cat_protocol::{Kind, Message, MessageId, MessageTree, normalize_url, parse_batch};
use serde::{Deserialize, Serialize};

use super::model::{NamedItem, NamedStat, OTHERS};
use crate::time::HOUR_MS;

pub const MAX_ENTRIES: usize = 20_000;
/// 明细分钟曲线条数，足够覆盖满额的类型和名称。
pub const MAX_SERIES: usize = 100_000;

/// 调用链和存储报表共用的一行。`type` 是分类，`target` 是对端应用、数据库、缓存或入口类型。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct LinkItem {
    pub target: String,
    pub host: String,
    pub local: String,
    /// `flatten` 读不回数字键的映射，耗时桶单独存放。
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub buckets: BTreeMap<u32, u64>,
    #[serde(flatten)]
    pub stat: NamedItem,
}

/// `(type, target, host, local, name)`
pub type LinkKey = (String, String, String, String, String);
pub type Links = BTreeMap<LinkKey, NamedStat>;

/// 一个时间点：`[次数, 失败数, 总和]`。`gauge` 为真时第三项是该时刻的取值。
pub type Point = [f64; 3];
pub type Minutes = (bool, BTreeMap<u32, Point>);

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SeriesItem {
    pub group: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub name: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub gauge: bool,
    pub points: BTreeMap<u32, Point>,
}

#[derive(Default)]
pub struct Extended {
    pub cross: Links,
    pub dependency: Links,
    pub matrix: Links,
    pub storage: Links,
    pub series: Series,
    /// 0 表示使用默认上限。
    pub max_links: usize,
    pub max_series: usize,
}

pub type Series = BTreeMap<(String, String, String), Minutes>;

pub fn is_call(kind: &str) -> bool {
    matches!(kind, "Call" | "PigeonCall" | "OctoCall")
}

pub fn is_service(kind: &str) -> bool {
    matches!(kind, "Service" | "PigeonService" | "OctoService")
}

pub fn is_cache(kind: &str) -> bool {
    kind.starts_with("Cache.") || kind.starts_with("Squirrel.") || kind == "Cache"
}

pub fn is_exception(kind: &str) -> bool {
    matches!(kind, "Exception" | "RuntimeException" | "Error")
}

pub fn minute_of(ms: i64) -> u32 {
    (ms.rem_euclid(HOUR_MS) / 60_000) as u32
}

pub fn add_point(into: &mut Point, p: Point, gauge: bool) {
    if gauge {
        *into = p;
    } else {
        for (a, b) in into.iter_mut().zip(p) {
            *a += b;
        }
    }
}

fn clip(s: &str) -> String {
    s.char_indices().nth(128).map_or(s, |(i, _)| &s[..i]).to_owned()
}

pub fn link<'m>(links: &'m mut Links, max: usize, kind: &str, target: &str, host: &str, local: &str, name: &str) -> &'m mut NamedStat {
    let mut key = (kind.to_owned(), clip(target), clip(host), clip(local), clip(name));
    if links.len() >= max && !links.contains_key(&key) {
        key = (kind.to_owned(), OTHERS.into(), String::new(), String::new(), OTHERS.into());
    }
    links.entry(key).or_default()
}

pub fn link_items(links: &Links, internal: bool) -> Vec<LinkItem> {
    links
        .iter()
        .map(|((kind, target, host, local, name), s)| {
            let mut stat = s.to_item(kind, name);
            let mut buckets = std::mem::take(&mut stat.durations);
            stat.detail = None;
            if !internal {
                stat.sum_us = None;
                buckets.clear();
            }
            LinkItem { target: target.clone(), host: host.clone(), local: local.clone(), buckets, stat }
        })
        .collect()
}

pub fn absorb_links(links: &mut Links, items: &[LinkItem]) {
    for i in items {
        link(links, usize::MAX, &i.stat.kind, &i.target, &i.host, &i.local, &i.stat.name)
            .merge(&NamedStat::from_item(&NamedItem { durations: i.buckets.clone(), ..i.stat.clone() }));
    }
}

struct Observation<'a> {
    success: bool,
    duration_us: u64,
    sample: &'a str,
}

impl Observation<'_> {
    fn record(&self, stat: &mut NamedStat) {
        stat.add_transaction(self.success, self.duration_us, self.sample);
    }
}

/// `jdbc:mysql://10.0.0.1:3306/shop?x=1` 拆成 `(shop, 10.0.0.1)`。不是 URL 时整体当库名。
fn parse_database(text: &str) -> (&str, &str) {
    let Some((_, rest)) = text.split_once("//") else { return (text, "") };
    let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
    let db = path.split(['?', ';']).next().unwrap_or_default();
    (if db.is_empty() { "default" } else { db }, host.split(':').next().unwrap_or_default())
}

fn sql_method<'a>(marked: Option<&'a str>, m: &Message<'_>) -> &'a str {
    let pick = |word: &str| ["select", "insert", "update", "delete"].into_iter().find(|k| word.eq_ignore_ascii_case(k));
    marked
        .filter(|s| !s.is_empty())
        .or_else(|| pick(m.data.split_whitespace().next().unwrap_or_default()))
        .or_else(|| {
            let lower = m.name.to_ascii_lowercase();
            ["select", "insert", "update", "delete"].into_iter().find(|k| lower.contains(k))
        })
        .unwrap_or("other")
}

/// 直接子事件。
fn child_events<'t, 'a>(messages: &'t [Message<'a>], depth: u32) -> impl Iterator<Item = &'t Message<'a>> {
    messages.iter().filter(move |m| m.kind == Kind::Event && m.depth == depth + 1)
}

pub fn series_items(series: &Series) -> Vec<SeriesItem> {
    series
        .iter()
        .map(|((group, kind, name), (gauge, points))| SeriesItem { group: group.clone(), kind: kind.clone(), name: name.clone(), gauge: *gauge, points: points.clone() })
        .collect()
}

/// 来自数据库的取值不覆盖内存里同一分钟的 gauge。
pub fn absorb_series(series: &mut Series, items: Vec<SeriesItem>) {
    for i in items {
        let points = &mut series.entry((i.group, i.kind, i.name)).or_insert_with(|| (i.gauge, BTreeMap::new())).1;
        for (minute, p) in i.points {
            match points.get_mut(&minute) {
                Some(existing) if !i.gauge => add_point(existing, p, false),
                Some(_) => {}
                None => {
                    points.insert(minute, p);
                }
            }
        }
    }
}

impl Extended {
    pub fn point(&mut self, group: &str, kind: &str, name: &str, minute: u32, p: Point, gauge: bool) {
        if p[0] == 0.0 && !gauge {
            return;
        }
        let max = if self.max_series == 0 { MAX_SERIES } else { self.max_series };
        // 汇总曲线、心跳和业务指标多留一倍余量。
        let limit = if gauge || !matches!(group, "transaction" | "event" | "problem" | "storage") { max * 2 } else { max };
        let key = (group.to_owned(), kind.to_owned(), name.to_owned());
        if self.series.len() < limit {
            add_point(self.series.entry(key).or_insert_with(|| (gauge, BTreeMap::new())).1.entry(minute).or_default(), p, gauge);
        } else if let Some((_, points)) = self.series.get_mut(&key) {
            add_point(points.entry(minute).or_default(), p, gauge);
        }
    }

    pub fn heartbeat(&mut self, ip: &str, minute: u32, xml: &str) {
        for (name, value) in heartbeat_values(xml) {
            self.point("heartbeat", ip, &name, minute, [1.0, 0.0, value], true);
        }
    }

    pub fn apply(&mut self, tree: &MessageTree<'_>) {
        let messages = &tree.messages;
        let Some(root) = messages.first() else { return };
        let local = tree.ip.as_ref();
        let max = if self.max_links == 0 { MAX_ENTRIES } else { self.max_links };
        // 每条消息子树的结束位置，避免逐条向后扫描。
        let mut ends = vec![messages.len(); messages.len()];
        let mut open: Vec<usize> = Vec::new();
        for (i, m) in messages.iter().enumerate() {
            while let Some(&top) = open.last()
                && messages[top].depth >= m.depth
            {
                ends[top] = i;
                open.pop();
            }
            open.push(i);
        }
        let truncated = messages.iter().rev().find(|m| m.depth == 1).is_some_and(|m| m.kind == Kind::Event && m.mtype == "RemoteCall" && m.name == "Next");
        let parent_domain = MessageId::parse(&tree.parent_message_id).map(|id| id.domain).filter(|d| *d != tree.domain);

        for (i, m) in messages.iter().enumerate() {
            if m.kind != Kind::Transaction || (i == 0 && truncated) {
                continue;
            }
            let kind = m.mtype.as_ref();
            let (call, service, sql, cache) = (is_call(kind), is_service(kind), kind == "SQL", is_cache(kind));
            if !(call || service || sql || cache) {
                continue;
            }
            let seen = Observation { success: m.status == "0", duration_us: m.duration_us, sample: &tree.message_id };
            if let Some(b) = parse_batch(m.kind, &m.data) {
                let (category, target, op) = if sql {
                    ("SQL", "default", sql_method(None, m))
                } else if cache {
                    ("Cache", kind, m.name.as_ref())
                } else {
                    continue;
                };
                link(&mut self.dependency, max, category, target, "", "", "").add_batch(&b);
                link(&mut self.storage, max, category, target, local, "", op).add_batch(&b);
                self.point("storage", category, &format!("{target};{local};{op}"), minute_of(m.timestamp_ms), [b.count as f64, b.fail as f64, b.sum_ms as f64], false);
                continue;
            }
            let inner = &messages[i + 1..ends[i]];
            let find = |suffixes: &[&str]| {
                child_events(inner, m.depth)
                    .find(|e| e.mtype.split_once('.').is_some_and(|(head, tail)| (is_call(head) || is_service(head)) && suffixes.contains(&tail)))
                    .map(|e| e.name.as_ref())
                    .filter(|v| !v.is_empty() && *v != "null")
            };
            let event = |t: &str| child_events(inner, m.depth).find(|e| e.mtype.eq_ignore_ascii_case(t)).map(|e| e.name.as_ref());
            if call {
                let remote = child_events(inner, m.depth)
                    .filter(|e| e.mtype == "RemoteCall" && e.name != "Next")
                    .find_map(|e| MessageId::parse(&e.data))
                    .map(|id| id.domain)
                    .filter(|d| *d != "default");
                // 没有对端埋点时，按 Pigeon 的 `应用:方法` 命名推断被调应用。
                let target = find(&["app"]).or(remote).or_else(|| m.name.split_once(':').map(|(app, _)| app).filter(|app| !app.is_empty()));
                let host = find(&["server", "client"]);
                if target.is_some() || host.is_some() {
                    let target = target.unwrap_or("unknown");
                    seen.record(link(&mut self.cross, max, "call", target, host.unwrap_or("unknown"), local, &m.name));
                    seen.record(link(&mut self.dependency, max, "RPC", target, "", "", ""));
                    seen.record(link(&mut self.storage, max, "RPC", target, host.unwrap_or("default"), "", "call"));
                    let minute = minute_of(m.timestamp_ms);
                    let point = [1.0, f64::from(u8::from(!seen.success)), m.duration_us as f64 / 1000.0];
                    self.point("storage", "RPC", &format!("{target};{};call", host.unwrap_or("default")), minute, point, false);
                    self.point("dependency", "RPC", target, minute, [1.0, f64::from(u8::from(!seen.success)), m.duration_us as f64 / 1000.0], false);
                }
            } else if service {
                let target = find(&["app"]).or(parent_domain.filter(|_| i == 0));
                let host = find(&["client"]);
                if target.is_some() || host.is_some() {
                    seen.record(link(&mut self.cross, max, "service", target.unwrap_or("unknown"), host.unwrap_or("unknown"), local, &m.name));
                }
            } else {
                let (category, target, host, op) = if sql {
                    let (db, host) = event("SQL.Database").map_or(("default", ""), parse_database);
                    ("SQL", db, if host.is_empty() { local } else { host }, sql_method(event("SQL.Method"), m))
                } else {
                    let host = child_events(inner, m.depth).find(|e| e.mtype.ends_with(".server")).map_or(local, |e| e.name.as_ref());
                    ("Cache", kind, host, m.name.as_ref())
                };
                seen.record(link(&mut self.dependency, max, category, target, "", "", ""));
                seen.record(link(&mut self.storage, max, category, target, host, "", op));
                let minute = minute_of(m.timestamp_ms);
                let point = [1.0, f64::from(u8::from(!seen.success)), m.duration_us as f64 / 1000.0];
                self.point("storage", category, &format!("{target};{host};{op}"), minute, point, false);
                self.point("dependency", category, target, minute, [1.0, f64::from(u8::from(!seen.success)), m.duration_us as f64 / 1000.0], false);
            }
        }

        if root.kind == Kind::Transaction && !truncated && (root.mtype == "URL" || is_service(&root.mtype)) && parse_batch(root.kind, &root.data).is_none() {
            let name = if root.mtype == "URL" { normalize_url(&root.name) } else { root.name.clone() };
            Observation { success: root.status == "0", duration_us: root.duration_us, sample: &tree.message_id }.record(link(
                &mut self.matrix,
                max,
                "Total",
                &root.mtype,
                "",
                "",
                &name,
            ));
            let mut until = 0;
            for (i, m) in messages.iter().enumerate().skip(1) {
                if i < until || m.kind != Kind::Transaction {
                    continue;
                }
                let part = if is_call(&m.mtype) {
                    "Call"
                } else if m.mtype == "SQL" {
                    "SQL"
                } else if is_cache(&m.mtype) {
                    "Cache"
                } else {
                    continue;
                };
                // 嵌套的同类调用只算外层。
                until = ends[i];
                Observation { success: m.status == "0", duration_us: m.duration_us, sample: &tree.message_id }.record(link(
                    &mut self.matrix,
                    max,
                    part,
                    &root.mtype,
                    "",
                    "",
                    &name,
                ));
            }
        }
    }
}

/// 极简 XML 标签遍历：`(标签名, 属性文本, 是否结束标签, 标签后的文本)`。
fn tags(xml: &str) -> impl Iterator<Item = (&str, &str, bool, &str)> {
    xml.split('<').skip(1).filter_map(|chunk| {
        let (head, text) = chunk.split_once('>')?;
        let (closing, head) = head.strip_prefix('/').map_or((false, head), |h| (true, h));
        let head = head.trim_end_matches('/');
        let (name, attrs) = head.split_once(char::is_whitespace).unwrap_or((head, ""));
        Some((name, attrs, closing, text))
    })
}

fn attr<'a>(attrs: &'a str, key: &str) -> Option<&'a str> {
    let mut rest = attrs;
    loop {
        let (k, tail) = rest.split_once('=')?;
        let tail = tail.trim_start();
        let quote = tail.chars().next().filter(|c| *c == '"' || *c == '\'')?;
        let (value, tail) = tail[1..].split_once(quote)?;
        if k.trim() == key {
            return Some(value);
        }
        rest = tail;
    }
}

/// 从 StatusInfo XML 取数值指标，名称形如 `System.LoadAverage`。
pub fn heartbeat_values(xml: &str) -> Vec<(String, f64)> {
    const CORE: [(&str, &str, &str); 9] = [
        ("os", "system-load-average", "System.LoadAverage"),
        ("os", "free-physical-memory", "System.FreePhysicalMemory"),
        ("os", "free-swap-space", "System.FreeSwapSpace"),
        ("runtime", "free-memory", "Runtime.FreeMemory"),
        ("memory", "heap-usage", "Memory.HeapUsage"),
        ("memory", "non-heap-usage", "Memory.NonHeapUsage"),
        ("thread", "count", "FrameworkThread.ActiveThread"),
        ("message", "produced", "CatUsage.Produced"),
        ("message", "overflowed", "CatUsage.Overflowed"),
    ];
    let mut out = BTreeMap::new();
    let mut extension = "";
    for (name, attrs, closing, _) in tags(xml) {
        let number = |key| attr(attrs, key).and_then(|v| v.parse::<f64>().ok()).filter(|v| v.is_finite());
        match (name, closing) {
            ("extension", true) => extension = "",
            (_, true) => {}
            ("extension", _) => extension = attr(attrs, "id").unwrap_or_default(),
            ("extensionDetail", _) => {
                if let (Some(id), Some(v)) = (attr(attrs, "id"), number("value"))
                    && out.len() < 500
                {
                    // 3.x 客户端的指标名已带前缀，如 `jvm.gc` 下的 `jvm.fullgc.count`。
                    let family = extension.split('.').next().unwrap_or_default();
                    let prefixed = extension.contains('.') && id.contains('.') || id.strip_prefix(family).is_some_and(|r| r.starts_with('.'));
                    out.insert(clip(&if prefixed { id.to_owned() } else { format!("{extension}.{id}") }), v);
                }
            }
            ("gc", _) => {
                if let (Some(gc), Some(v)) = (attr(attrs, "name"), number("count")) {
                    out.insert(clip(&format!("GC.{}Count", gc.replace(' ', ""))), v);
                    if let Some(t) = number("time") {
                        out.insert(clip(&format!("GC.{}Time", gc.replace(' ', ""))), t);
                    }
                }
            }
            _ => {
                for (_, key, label) in CORE.iter().filter(|(tag, _, _)| *tag == name) {
                    if let Some(v) = number(key) {
                        out.insert((*label).to_owned(), v);
                    }
                }
            }
        }
    }
    out.into_iter().collect()
}

/// StatusInfo 里的 jar 列表 `(名称, 版本)`。
pub fn heartbeat_jars(xml: &str) -> Vec<(String, String)> {
    let custom = || tags(xml).find(|(n, a, _, _)| *n == "customInfo" && attr(a, "key") == Some("system.java.classpath")).and_then(|(_, a, _, _)| attr(a, "value"));
    let Some(body) = xml.split_once("<java-classpath>").and_then(|(_, rest)| rest.split("</java-classpath>").next()).or_else(custom) else { return Vec::new() };
    let body = body.trim();
    let body = body.strip_prefix("<![CDATA[").and_then(|b| b.strip_suffix("]]>")).unwrap_or(body);
    body.split([',', ':', ';'])
        .filter_map(|path| {
            let file = path.trim().rsplit(['/', '\\']).next()?.strip_suffix(".jar")?;
            let split = file.match_indices('-').map(|(i, _)| i).find(|i| file[i + 1..].starts_with(|c: char| c.is_ascii_digit()));
            Some(split.map_or((file.to_owned(), "-".to_owned()), |i| (file[..i].to_owned(), file[i + 1..].to_owned())))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m<'a>(kind: Kind, depth: u32, t: &'a str, n: &'a str, data: &'a str, ms: u64) -> Message<'a> {
        Message { kind, depth, timestamp_ms: 120_000, mtype: t.into(), name: n.into(), status: "0".into(), data: data.into(), duration_us: ms * 1000 }
    }

    #[test]
    fn analyzes_calls_storage_and_matrix() {
        use Kind::{Event as E, Transaction as T};
        let tree = MessageTree {
            domain: "shop".into(),
            ip: "10.0.0.1".into(),
            message_id: "shop-0a000001-1-1".into(),
            parent_message_id: "gateway-0a000009-1-7".into(),
            messages: vec![
                m(T, 0, "Service", "Shop.buy", "", 100),
                m(T, 1, "PigeonCall", "User.get", "", 40),
                m(E, 2, "PigeonCall.app", "user", "", 0),
                m(E, 2, "PigeonCall.server", "10.0.0.2", "", 0),
                m(T, 1, "Call", "pay", "", 20),
                m(E, 2, "RemoteCall", "", "billing-0a000001-1-9", 0),
                m(T, 1, "SQL", "q", "", 30),
                m(E, 2, "SQL.Database", "jdbc:mysql://10.0.0.3:3306/orders?x=1", "", 0),
                m(E, 2, "SQL.Method", "insert", "", 0),
                m(T, 1, "Cache.redis", "get", "", 5),
            ],
            ..Default::default()
        };
        let mut x = Extended::default();
        x.apply(&tree);
        let keys = |l: &Links| l.keys().map(|k| format!("{}>{}@{}", k.0, k.1, k.2)).collect::<Vec<_>>();
        assert_eq!(keys(&x.cross), ["call>billing@unknown", "call>user@10.0.0.2", "service>gateway@unknown"]);
        assert_eq!(keys(&x.dependency), ["Cache>Cache.redis@", "RPC>billing@", "RPC>user@", "SQL>orders@"]);
        assert!(keys(&x.storage).contains(&"SQL>orders@10.0.0.3".to_owned()));
        assert_eq!(x.matrix.values().map(|s| s.count).sum::<u64>(), 5);
        assert_eq!(x.series[&("dependency".into(), "RPC".into(), "user".into())].1[&2], [1.0, 0.0, 40.0]);

        let json = serde_json::to_string(&link_items(&x.cross, true)).unwrap();
        let mut back = Links::new();
        absorb_links(&mut back, &serde_json::from_str::<Vec<LinkItem>>(&json).unwrap());
        assert_eq!(back, x.cross);
    }

    #[test]
    fn reads_heartbeat_xml() {
        let xml = r#"<status timestamp="x"><runtime><java-classpath><![CDATA[/a/cat-client-3.1.0.jar:./b.jar:classes]]></java-classpath></runtime>
<os available-processors="4" system-load-average="1.5"/><extension id="JVMHeap"><extensionDetail id="Eden" value="7.0"/></extension></status>"#;
        assert_eq!(heartbeat_values(xml), [("JVMHeap.Eden".to_owned(), 7.0), ("System.LoadAverage".to_owned(), 1.5)]);
        assert_eq!(heartbeat_jars(xml), [("cat-client".to_owned(), "3.1.0".to_owned()), ("b".to_owned(), "-".to_owned())]);
        let newer = r#"<status><extension id="jvm.gc"><extensionDetail id="jvm.fullgc.count" value="2.0"/></extension><customInfo key="system.java.classpath" value="guava-30.1.jar"/></status>"#;
        assert_eq!(heartbeat_values(newer), [("jvm.fullgc.count".to_owned(), 2.0)]);
        assert_eq!(heartbeat_jars(newer), [("guava".to_owned(), "30.1".to_owned())]);
    }
}
