//! 内置告警。按分钟曲线检查最近几个完整分钟，经策略选择通道和接收人，通过 HTTP 网关或 SMTP 通知。
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::time::Duration;

use chrono::NaiveDateTime;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::app::AppState;
use crate::db::Database;
use crate::expr::Expr;
use crate::ops::{BusinessItem, Ops};
use crate::report::aggregator::HourState;
use crate::report::extended::{Point, add_point, is_exception};
use crate::report::model::ReportKind;
use crate::report::service::{PEER_HEADER, STATE_DOMAIN};
use crate::time::{hour_of, now_ms, period_datetime};

const SOURCES: [&str; 8] = ["transaction", "event", "problem", "business", "heartbeat", "dependency", "storage", "system"];
const METRICS: [&str; 5] = ["count", "fail", "failPercent", "avg", "sum"];
const CONDITIONS: [&str; 11] = ["max", "min", "sum", "sumMin", "rise", "drop", "riseVal", "dropVal", "fluctuateUp", "fluctuateDown", "expr"];
const VARS: [&str; 8] = ["last", "avg", "sum", "max", "min", "first", "base", "n"];
const RECOVERED: &str = "recovered";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct AlertConfig {
    pub rules: Vec<Rule>,
    pub channels: Vec<Channel>,
    pub policies: Vec<Policy>,
    pub receivers: Vec<Receiver>,
    pub exceptions: Vec<ExceptionLimit>,
    pub excludes: Vec<Exclusion>,
    /// 全局暂停发送；记录仍会保存。
    pub paused: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Rule {
    pub name: String,
    pub enabled: bool,
    pub source: String,
    /// `*` 表示所有应用。
    pub domain: String,
    #[serde(rename = "type")]
    pub kind: String,
    /// Storage 的格式是 `存储;机器;操作`，每段都可写 `*`。系统告警填节点状态指标，类型填节点。
    pub target: String,
    pub metric: String,
    pub condition: String,
    pub threshold: f64,
    pub minutes: u32,
    pub level: String,
    pub cooldown_minutes: u32,
    /// `condition = expr` 时的表达式，可用 last、first、avg、sum、max、min、base、n。
    pub expression: String,
    /// 每日生效时段 `HH:MM`，可跨零点。
    pub start: String,
    pub end: String,
    /// 必须同时满足的其他条件。
    pub and: Vec<Sub>,
    /// 其他级别的条件组。与主条件一起评估，取级别最高的命中项。
    pub or: Vec<Alternative>,
    /// 同组规则在同一应用只报 `priority` 最大的一条。
    pub group: String,
    pub priority: i32,
    /// 指定通道名；为空时按策略。
    pub channels: Vec<String>,
    /// 连续多少分钟不再触发后发恢复通知，0 表示不通知。
    pub recover_minutes: u32,
    /// 心跳按差值（相邻分钟增量）判断。
    pub delta: bool,
}

impl Default for Rule {
    fn default() -> Self {
        Self {
            name: String::new(),
            enabled: true,
            source: "transaction".into(),
            domain: "*".into(),
            kind: "*".into(),
            target: "*".into(),
            metric: "count".into(),
            condition: "max".into(),
            threshold: 0.0,
            minutes: 1,
            level: "warning".into(),
            cooldown_minutes: 10,
            expression: String::new(),
            start: String::new(),
            end: String::new(),
            and: Vec::new(),
            or: Vec::new(),
            group: String::new(),
            priority: 0,
            channels: Vec::new(),
            recover_minutes: 0,
            delta: false,
        }
    }
}

/// 附加条件。`metric`、`minutes` 为空时沿用主条件。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Sub {
    pub metric: String,
    pub condition: String,
    pub threshold: f64,
    pub minutes: u32,
    pub expression: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Alternative {
    pub level: String,
    pub all: Vec<Sub>,
}

/// 按来源、应用、级别选择通道与节奏。更具体的策略优先。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Policy {
    pub source: String,
    pub domain: String,
    pub level: String,
    pub channels: Vec<String>,
    pub suspend_minutes: Option<u32>,
    pub recover_minutes: Option<u32>,
}

/// 接收人。`domain` 为空时是该来源的默认接收人，与项目接收人合并。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Receiver {
    pub source: String,
    pub domain: String,
    pub enabled: bool,
    pub email: String,
    pub phone: String,
    pub im: String,
}

impl Default for Receiver {
    fn default() -> Self {
        Self { source: "*".into(), domain: String::new(), enabled: true, email: String::new(), phone: String::new(), im: String::new() }
    }
}

/// 每分钟异常数阈值。应用 `default` 兜底，名称 `Total` 表示全部异常。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ExceptionLimit {
    pub domain: String,
    pub name: String,
    pub warning: f64,
    pub error: f64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Exclusion {
    pub domain: String,
    pub name: String,
}

fn is_default_domain(d: &str) -> bool {
    any(d) || d.eq_ignore_ascii_case("default")
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Channel {
    pub name: String,
    pub enabled: bool,
    pub url: String,
    /// json / wecom / dingtalk / feishu / custom / smtp
    pub format: String,
    /// `custom` 的请求体模板，可用 `${title}`、`${content}`、`${receiver}`、`${domain}`、`${type}`、`${time}`。
    pub template: String,
    pub receiver: String,
    /// 取接收人的哪一栏：email / phone / im。为空时只发给通道自己的接收人或项目联系人。
    pub contact: String,
    /// POST / GET
    pub method: String,
    /// 非空时响应体需包含它才算成功。
    pub success_code: String,
    /// 多个接收人一次发送；否则逐个发送。
    pub batch: bool,
}

impl Default for Channel {
    fn default() -> Self {
        Self {
            name: String::new(),
            enabled: true,
            url: String::new(),
            format: "json".into(),
            template: String::new(),
            receiver: String::new(),
            contact: String::new(),
            method: "POST".into(),
            success_code: String::new(),
            batch: true,
        }
    }
}

fn clock(text: &str) -> Option<u32> {
    let (h, m) = text.split_once(':')?;
    let (h, m): (u32, u32) = (h.parse().ok()?, m.parse().ok()?);
    (m < 60 && (h < 24 || (h == 24 && m == 0))).then_some(h * 60 + m)
}

fn check_condition(metric: &str, condition: &str, minutes: u32, expression: &str) -> Result<(), String> {
    if !METRICS.contains(&metric) || !CONDITIONS.contains(&condition) {
        return Err("指标或条件不支持".into());
    }
    if !(1..=60).contains(&minutes) {
        return Err("持续分钟数需在 1 到 60 之间".into());
    }
    if condition.starts_with("fluctuate") && minutes < 2 {
        return Err("波动条件至少需要 2 分钟".into());
    }
    if condition == "expr" {
        let e = Expr::parse(expression)?;
        if e.refs().iter().any(|r| r.len() != 1 || !VARS.contains(&r[0].as_str())) {
            return Err(format!("表达式只能使用 {}", VARS.join("、")));
        }
    }
    Ok(())
}

fn level_ok(level: &str) -> bool {
    matches!(level, "warning" | "error")
}

impl Rule {
    /// 主条件和备选条件展开成独立规则组。
    fn branches(&self) -> Vec<(String, Vec<Rule>)> {
        let with = |s: &Sub| Rule {
            metric: if s.metric.is_empty() { self.metric.clone() } else { s.metric.clone() },
            condition: s.condition.clone(),
            threshold: s.threshold,
            minutes: if s.minutes == 0 { self.minutes } else { s.minutes },
            expression: s.expression.clone(),
            and: Vec::new(),
            or: Vec::new(),
            ..self.clone()
        };
        let main =
            std::iter::once(with(&Sub { condition: self.condition.clone(), threshold: self.threshold, expression: self.expression.clone(), ..Default::default() }));
        let mut all = vec![(self.level.clone(), main.chain(self.and.iter().map(with)).collect::<Vec<_>>())];
        all.extend(self.or.iter().map(|a| (a.level.clone(), a.all.iter().map(with).collect())));
        all.sort_by_key(|(level, _)| level != "error");
        all
    }

    fn active(&self, minute_of_day: u32) -> bool {
        match (clock(&self.start), clock(&self.end)) {
            (Some(a), Some(b)) if a <= b => (a..b).contains(&minute_of_day),
            (Some(a), Some(b)) => minute_of_day >= a || minute_of_day < b,
            _ => true,
        }
    }
}

impl AlertConfig {
    pub fn validate(&self) -> Result<(), String> {
        for (i, r) in self.rules.iter().enumerate() {
            let bad = |why: &str| Err(format!("规则「{}」: {why}", r.name));
            if r.name.trim().is_empty() || r.name.chars().count() > 100 || self.rules[..i].iter().any(|o| o.name == r.name) {
                return bad("名称为空、过长或重复");
            }
            if !SOURCES.contains(&r.source.as_str()) {
                return bad("来源不支持");
            }
            if r.source == "system" && !matches!(r.target.as_str(), "node" | "delay" | "dumpLoss" | "offline") {
                return bad("系统指标只能是 node、delay、dumpLoss、offline");
            }
            if r.cooldown_minutes > 1440 || r.recover_minutes > 1440 {
                return bad("静默和恢复时间不超过 1440 分钟");
            }
            if !(r.start.is_empty() && r.end.is_empty()) && (clock(&r.start).is_none() || clock(&r.end).is_none()) {
                return bad("生效时段格式为 HH:MM");
            }
            for (level, subs) in r.branches() {
                if !level_ok(&level) {
                    return bad("级别只能是 warning 或 error");
                }
                if subs.is_empty() {
                    return bad("备选条件不能为空");
                }
                for s in subs {
                    check_condition(&s.metric, &s.condition, s.minutes, &s.expression).or_else(|e| bad(&e))?;
                }
            }
        }
        for (i, c) in self.channels.iter().enumerate() {
            let smtp = c.format == "smtp";
            let url_ok = smtp || reqwest::Url::parse(&c.url).is_ok_and(|u| matches!(u.scheme(), "http" | "https") && u.host().is_some());
            if c.name.trim().is_empty() || !url_ok {
                return Err(format!("通道「{}」: 需要名称和合法的 http(s) 地址", c.name));
            }
            if self.channels[..i].iter().any(|o| o.name == c.name) {
                return Err(format!("通道名称重复: {}", c.name));
            }
            if !(smtp || matches!(c.format.as_str(), "json" | "wecom" | "dingtalk" | "feishu" | "custom")) || (c.format == "custom" && c.template.trim().is_empty()) {
                return Err(format!("通道「{}」: 格式不支持或缺少模板", c.name));
            }
            if !matches!(c.method.as_str(), "POST" | "GET") || !matches!(c.contact.as_str(), "" | "email" | "phone" | "im") {
                return Err(format!("通道「{}」: 请求方法或接收人类型不支持", c.name));
            }
        }
        for name in self.rules.iter().flat_map(|r| &r.channels).chain(self.policies.iter().flat_map(|p| &p.channels)) {
            if !self.channels.iter().any(|c| c.name == *name) {
                return Err(format!("通道不存在: {name}"));
            }
        }
        if self.policies.iter().any(|p| p.suspend_minutes.unwrap_or(0) > 1440 || p.recover_minutes.unwrap_or(0) > 1440) {
            return Err("静默和恢复时间不超过 1440 分钟".into());
        }
        if self.exceptions.iter().any(|e| e.domain.is_empty() || e.name.is_empty() || (e.warning <= 0.0 && e.error <= 0.0))
            || self.excludes.iter().any(|e| e.name.is_empty())
        {
            return Err("异常阈值需填写应用、名称和至少一个阈值，排除项需填写名称".into());
        }
        Ok(())
    }

    fn policy(&self, source: &str, domain: &str, level: &str) -> Option<&Policy> {
        self.policies
            .iter()
            .filter(|p| matches(&p.source, source) && (is_default_domain(&p.domain) || p.domain == domain) && matches(&p.level, level))
            .max_by_key(|p| (!is_default_domain(&p.domain), !any(&p.source), !any(&p.level)))
    }

    pub fn excluded(&self, domain: &str, name: &str) -> bool {
        self.excludes.iter().any(|e| (is_default_domain(&e.domain) || e.domain == domain) && e.name == name)
    }

    /// 应用自己的异常阈值覆盖同名的默认阈值。
    fn exception_rules(&self, domain: &str) -> Vec<Rule> {
        let mut chosen: BTreeMap<&str, &ExceptionLimit> = BTreeMap::new();
        for e in self.exceptions.iter().filter(|e| is_default_domain(&e.domain)) {
            chosen.insert(&e.name, e);
        }
        for e in self.exceptions.iter().filter(|e| e.domain == domain) {
            chosen.insert(&e.name, e);
        }
        chosen
            .into_values()
            .filter_map(|e| {
                let mut levels = [("error", e.error), ("warning", e.warning)].into_iter().filter(|(_, t)| *t > 0.0);
                let (level, threshold) = levels.next()?;
                Some(Rule {
                    name: format!("异常 {}", e.name),
                    source: "exception".into(),
                    domain: domain.into(),
                    kind: "error".into(),
                    target: if e.name.eq_ignore_ascii_case("total") { "*".into() } else { e.name.clone() },
                    // 原版在达到阈值时触发。
                    threshold: threshold - 0.5,
                    level: level.into(),
                    cooldown_minutes: 5,
                    recover_minutes: 5,
                    or: levels
                        .map(|(l, t)| Alternative { level: l.into(), all: vec![Sub { condition: "max".into(), threshold: t - 0.5, ..Default::default() }] })
                        .collect(),
                    ..Default::default()
                })
            })
            .collect()
    }

    fn recipients(&self, ops: &Ops, c: &Channel, source: &str, domain: &str) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        let mut add = |list: &str| {
            for r in list.split([',', ';']).map(str::trim).filter(|r| !r.is_empty()) {
                if !out.iter().any(|o| o == r) {
                    out.push(r.to_owned());
                }
            }
        };
        let contact = contact_of(c);
        if contact.is_empty() {
            let fallback = ops.project(domain).map(|p| p.contact.clone()).unwrap_or_default();
            return vec![if c.receiver.is_empty() { fallback } else { c.receiver.clone() }];
        }
        add(&c.receiver);
        for r in self.receivers.iter().filter(|r| r.enabled && matches(&r.source, source) && (is_default_domain(&r.domain) || r.domain == domain)) {
            add(match contact {
                "email" => &r.email,
                "phone" => &r.phone,
                _ => &r.im,
            });
        }
        if contact == "email"
            && let Some(p) = ops.project(domain).filter(|p| p.contact.contains('@'))
        {
            add(&p.contact);
        }
        out
    }
}

fn contact_of(c: &Channel) -> &str {
    if c.format == "smtp" { "email" } else { &c.contact }
}

fn matches(pattern: &str, value: &str) -> bool {
    pattern.is_empty() || pattern == "*" || pattern == value
}

fn any(pattern: &str) -> bool {
    pattern.is_empty() || pattern == "*"
}

/// 规则在某一分钟的合计。没有数据时返回 `None`。
fn target_hit(rule: &Rule, name: &str) -> bool {
    if rule.source == "storage" && !any(&rule.target) {
        let mut have = name.split(';');
        return rule.target.split(';').all(|want| have.next().is_some_and(|h| matches(want, h)));
    }
    matches(&rule.target, name)
}

fn point_at(rule: &Rule, state: &HourState, minute: u32, skip: &dyn Fn(&str) -> bool) -> Option<Point> {
    let by_type = matches!(rule.source.as_str(), "transaction" | "event") && any(&rule.target);
    let exception = rule.source == "exception";
    let group = match rule.source.as_str() {
        s if by_type => format!("{s}Type"),
        "exception" => "problem".into(),
        "system" => "state".into(),
        s => s.to_owned(),
    };
    let mut total: Option<Point> = None;
    for ((g, kind, name), (gauge, points)) in &state.extra.series {
        if *g != group || !(if exception { is_exception(kind) } else { matches(&rule.kind, kind) }) || !target_hit(rule, name) || skip(name) {
            continue;
        }
        let mut found = points.get(&minute).copied();
        if rule.delta && *gauge {
            found = found.zip(points.range(..minute).next_back()).map(|(p, (_, before))| [1.0, 0.0, (p[2] - before[2]).max(0.0)]);
        }
        if let Some(p) = found.as_ref() {
            // 多条 gauge 命中时取最大值。
            match &mut total {
                Some(t) if *gauge => t[2] = t[2].max(p[2]),
                Some(t) => add_point(t, *p, false),
                None => total = Some(*p),
            }
        }
    }
    total
}

pub fn value_of(metric: &str, p: Point) -> f64 {
    let per = |v: f64| if p[0] > 0.0 { v / p[0] } else { 0.0 };
    match metric {
        "fail" => p[1],
        "failPercent" => per(p[1] * 100.0),
        "avg" => per(p[2]),
        "sum" => p[2],
        _ => p[0],
    }
}

fn change(now: f64, base: f64) -> f64 {
    if base == 0.0 { if now > 0.0 { 100.0 } else { 0.0 } } else { (now - base) / base.abs() * 100.0 }
}

/// 触发时返回展示用的取值。除总量条件外，要求窗口内每一分钟都满足。
pub fn evaluate(condition: &str, threshold: f64, values: &[f64], baseline: &[f64]) -> Option<f64> {
    let last = *values.last()?;
    let all = |f: &dyn Fn(usize, f64) -> bool| values.iter().enumerate().all(|(i, v)| f(i, *v));
    let (hit, shown) = match condition {
        "max" => (all(&|_, v| v > threshold), last),
        "min" => (all(&|_, v| v < threshold), last),
        "sum" => {
            let s = values.iter().sum();
            (s > threshold, s)
        }
        "sumMin" => {
            let s: f64 = values.iter().sum();
            (s < threshold, s)
        }
        "rise" => (!baseline.is_empty() && all(&|i, v| change(v, baseline[i]) > threshold), last),
        "drop" => (!baseline.is_empty() && all(&|i, v| -change(v, baseline[i]) > threshold), last),
        "riseVal" => (!baseline.is_empty() && all(&|i, v| v - baseline[i] > threshold), last),
        "dropVal" => (!baseline.is_empty() && all(&|i, v| baseline[i] - v > threshold), last),
        "fluctuateUp" => (values.len() > 1 && all(&|i, v| i == 0 || change(v, values[i - 1]) > threshold), last),
        "fluctuateDown" => (values.len() > 1 && all(&|i, v| i == 0 || -change(v, values[i - 1]) > threshold), last),
        _ => (false, last),
    };
    hit.then_some(shown)
}

fn judge(rule: &Rule, values: &[f64], baseline: &[f64]) -> Option<f64> {
    if rule.condition != "expr" {
        return evaluate(&rule.condition, rule.threshold, values, baseline);
    }
    let mean = |v: &[f64]| if v.is_empty() { 0.0 } else { v.iter().sum::<f64>() / v.len() as f64 };
    let last = *values.last()?;
    let get = |r: &[String]| match r[0].as_str() {
        "last" => last,
        "first" => values[0],
        "avg" => mean(values),
        "sum" => values.iter().sum(),
        "max" => values.iter().copied().fold(f64::MIN, f64::max),
        "min" => values.iter().copied().fold(f64::MAX, f64::min),
        "base" => mean(baseline),
        _ => values.len() as f64,
    };
    (Expr::parse(&rule.expression).ok()?.eval(&get) != 0.0).then_some(last)
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct AlertRecord {
    pub rule_name: String,
    pub source: String,
    pub level: String,
    pub domain: String,
    pub alert_time: String,
    pub alert_value: f64,
    pub content: String,
    pub delivery: String,
}

pub async fn records(db: &Database, from: NaiveDateTime, to: NaiveDateTime, domain: &str) -> anyhow::Result<Vec<AlertRecord>> {
    let sql = "SELECT rule_name, source, level, domain, DATE_FORMAT(alert_time, '%Y-%m-%dT%H:%i:%s') AS alert_time, alert_value, content, delivery \
        FROM alert_record WHERE alert_time>=? AND alert_time<? AND (?='' OR domain=?) AND del_flag=0 ORDER BY id DESC LIMIT 500";
    type Row = (String, String, String, String, String, f64, String, String);
    let rows: Vec<Row> = sqlx::query_as(sql).bind(from).bind(to).bind(domain).bind(domain).fetch_all(&db.pool).await?;
    Ok(rows
        .into_iter()
        .map(|(rule_name, source, level, domain, alert_time, alert_value, content, delivery)| AlertRecord {
            rule_name,
            source,
            level,
            domain,
            alert_time,
            alert_value,
            content,
            delivery,
        })
        .collect())
}

fn payload(c: &Channel, r: &AlertRecord, receiver: &str) -> (bool, String) {
    let title = r.heading();
    let text = format!("{title}\n{}", r.content);
    let body = match c.format.as_str() {
        "wecom" | "dingtalk" => json!({ "msgtype": "text", "text": { "content": text } }),
        "feishu" => json!({ "msg_type": "text", "content": { "text": text } }),
        "custom" => {
            let is_json = c.template.trim_start().starts_with(['{', '[']);
            let esc = |v: &str| {
                if is_json {
                    let q = Value::from(v).to_string();
                    q[1..q.len() - 1].to_owned()
                } else {
                    v.bytes().map(|b| if b.is_ascii_alphanumeric() { char::from(b).to_string() } else { format!("%{b:02X}") }).collect()
                }
            };
            let vars = [
                ("${title}", title.as_str()),
                ("${content}", &r.content),
                ("${receiver}", receiver),
                ("${domain}", &r.domain),
                ("${type}", &r.source),
                ("${time}", &r.alert_time),
            ];
            return (is_json, vars.iter().fold(c.template.clone(), |acc, (k, v)| acc.replace(k, &esc(v))));
        }
        _ => {
            json!({ "title": title, "content": r.content, "receiver": receiver, "domain": r.domain, "type": r.source, "level": r.level, "value": r.alert_value, "time": r.alert_time })
        }
    };
    (true, body.to_string())
}

impl AlertRecord {
    fn title(&self) -> String {
        format!("{} {}", self.domain, self.rule_name)
    }

    fn heading(&self) -> String {
        format!("[CAT {}] {}", if self.level == RECOVERED { "告警恢复" } else { &self.level }, self.title())
    }
}

async fn mail(app: &AppState, r: &AlertRecord, to: &[String]) -> Result<(), String> {
    use lettre::message::header::ContentType;
    use lettre::transport::smtp::authentication::Credentials;
    use lettre::{AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor};
    let smtp = app.settings.smtp.as_ref().ok_or("服务端未配置 CAT_SMTP_HOST")?;
    let err = |e: &dyn std::fmt::Display| e.to_string();
    let mut message = Message::builder().from(smtp.from.parse().map_err(|e| err(&e))?).subject(r.heading());
    for t in to {
        message = message.to(t.parse().map_err(|e| format!("收件地址无效: {e}"))?);
    }
    let message = message.header(ContentType::TEXT_PLAIN).body(format!("{}\n\n{}", r.content, r.alert_time)).map_err(|e| err(&e))?;
    let mut builder = match smtp.tls.as_str() {
        "tls" => AsyncSmtpTransport::<Tokio1Executor>::relay(&smtp.host).map_err(|e| err(&e))?,
        "starttls" => AsyncSmtpTransport::<Tokio1Executor>::starttls_relay(&smtp.host).map_err(|e| err(&e))?,
        _ => AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(&smtp.host),
    }
    .port(smtp.port)
    .timeout(Some(Duration::from_secs(10)));
    if let Some((user, password)) = &smtp.login {
        builder = builder.credentials(Credentials::new(user.clone(), password.clone()));
    }
    builder.build().send(message).await.map(|_| ()).map_err(|e| err(&e))
}

async fn post(app: &AppState, c: &Channel, r: &AlertRecord, receiver: &str) -> Result<(), String> {
    let (is_json, body) = payload(c, r, receiver);
    let client = &app.cluster.client;
    let request = if c.method == "GET" {
        let url = if c.format == "custom" && !is_json {
            format!("{}{}{body}", c.url, if c.url.contains('?') { '&' } else { '?' })
        } else {
            let pairs = [("title", r.heading()), ("content", r.content.clone()), ("receiver", receiver.into()), ("domain", r.domain.clone()), ("type", r.source.clone())];
            reqwest::Url::parse_with_params(&c.url, pairs).map_err(|e| e.to_string())?.to_string()
        };
        client.get(url)
    } else {
        client.post(&c.url).header("content-type", if is_json { "application/json" } else { "application/x-www-form-urlencoded" }).body(body)
    };
    match request.send().await {
        Ok(resp) if resp.status().is_success() => {
            if c.success_code.is_empty() || resp.text().await.unwrap_or_default().contains(&c.success_code) {
                Ok(())
            } else {
                Err("响应不含成功标识".into())
            }
        }
        Ok(resp) => Err(format!("HTTP {}", resp.status().as_u16())),
        // 地址里常有密钥，不带进结果。
        Err(e) => Err(e.without_url().to_string()),
    }
}

/// 交给发送节点的一次投递。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Outgoing {
    pub channel: Channel,
    pub record: AlertRecord,
    pub receivers: Vec<String>,
}

pub async fn send_here(app: &AppState, o: &Outgoing) -> Result<(), String> {
    let groups: Vec<Vec<String>> = if o.channel.batch { vec![o.receivers.clone()] } else { o.receivers.iter().map(|r| vec![r.clone()]).collect() };
    let mut failure = None;
    let mut sent = false;
    for g in groups {
        let result = if o.channel.format == "smtp" { mail(app, &o.record, &g).await } else { post(app, &o.channel, &o.record, &g.join(",")).await };
        match result {
            Ok(()) => sent = true,
            Err(e) => failure = Some(e),
        }
    }
    match failure {
        Some(e) if !sent => Err(e),
        _ => Ok(()),
    }
}

async fn dispatch(app: &AppState, o: Outgoing) -> Result<(), String> {
    if o.receivers.is_empty() {
        return Err("没有接收人".into());
    }
    if app.has_role("send") {
        return send_here(app, &o).await;
    }
    let node = crate::cluster::sender(app).ok_or("没有可用的发送节点")?;
    let request = app.cluster.client.post(format!("{}/api/cluster/send", node.http_url)).timeout(Duration::from_secs(60));
    let reply: Value = request
        .header(PEER_HEADER, crate::auth::peer_token(&app.settings))
        .json(&o)
        .send()
        .await
        .map_err(|e| e.without_url().to_string())?
        .json()
        .await
        .map_err(|e| e.without_url().to_string())?;
    if reply["code"] == 0 { Ok(()) } else { Err(reply["message"].as_str().unwrap_or("发送节点出错").to_owned()) }
}

pub async fn deliver(app: &AppState, c: &Channel, r: &AlertRecord) -> Result<(), String> {
    let receivers = app.alerts().recipients(&app.ops(), c, &r.source, &r.domain);
    dispatch(app, Outgoing { channel: c.clone(), record: r.clone(), receivers }).await
}

/// 直接发给指定接收人，对应原版外部调用发送接口。
pub async fn send_to(app: &AppState, channel: &str, r: &AlertRecord, receivers: Vec<String>) -> Result<(), String> {
    let c = app.alerts().channels.iter().find(|c| c.name == channel).cloned().ok_or("通道不存在")?;
    dispatch(app, Outgoing { channel: c, record: r.clone(), receivers }).await
}

async fn notify(app: &AppState, active: &Active, level: &str, r: &AlertRecord) -> String {
    let config = app.alerts();
    if config.paused {
        return "已暂停发送".into();
    }
    let chosen =
        if active.channels.is_empty() { config.policy(&r.source, &r.domain, level).map(|p| p.channels.as_slice()).unwrap_or_default() } else { &active.channels };
    let ops = app.ops();
    let mut results = Vec::new();
    for c in config.channels.iter().filter(|c| c.enabled && (chosen.is_empty() || chosen.contains(&c.name))) {
        let receivers = config.recipients(&ops, c, &r.source, &r.domain);
        results.push(match dispatch(app, Outgoing { channel: c.clone(), record: r.clone(), receivers }).await {
            Ok(()) => format!("{}: ok", c.name),
            Err(e) => {
                tracing::warn!(channel = c.name, "告警发送失败: {e}");
                format!("{}: {e}", c.name)
            }
        });
    }
    results.join("; ").chars().take(500).collect()
}

type Cache = HashMap<(String, i64), HourState>;

pub async fn load<'c>(app: &AppState, cache: &'c mut HashMap<(String, i64), HourState>, domain: &str, hour: i64) -> anyhow::Result<&'c HourState> {
    let key = (domain.to_owned(), hour);
    if !cache.contains_key(&key) {
        let state = app.reports.snapshot(ReportKind::Series, domain, hour).await?;
        cache.insert(key.clone(), state);
    }
    Ok(&cache[&key])
}

/// 一个业务指标一小时的分钟合计（合并所有标签）以及是否 gauge。
pub fn metric_minutes(state: &HourState, id: &str) -> (bool, BTreeMap<u32, Point>) {
    let (mut any_gauge, mut out) = (false, BTreeMap::new());
    for ((_, _, _), (gauge, points)) in state.extra.series.iter().filter(|((g, _, n), _)| g == "business" && n == id) {
        any_gauge |= gauge;
        for (m, p) in points {
            add_point(out.entry(*m).or_insert([0.0; 3]), *p, *gauge);
        }
    }
    (any_gauge, out)
}

/// 在各输入至少有一个有值的时刻计算自定义指标。
pub fn compute(e: &Expr, inputs: &HashMap<Vec<String>, BTreeMap<String, f64>>) -> BTreeMap<String, f64> {
    let keys: BTreeSet<&String> = inputs.values().flat_map(|v| v.keys()).collect();
    keys.into_iter().map(|k| (k.clone(), e.eval(&|r| inputs.get(r).and_then(|v| v.get(k)).copied().unwrap_or(0.0)))).collect()
}

pub async fn custom_minutes(app: &AppState, cache: &mut HashMap<(String, i64), HourState>, item: &BusinessItem, hour: i64) -> anyhow::Result<BTreeMap<u32, f64>> {
    let Ok(e) = Expr::parse(&item.expression) else { return Ok(BTreeMap::new()) };
    let mut inputs = HashMap::new();
    for r in e.refs().into_iter().filter(|r| r.len() == 3) {
        let (gauge, points) = metric_minutes(load(app, cache, &r[0], hour).await?, &r[1]);
        let metric = if gauge { "sum" } else { r[2].as_str() };
        inputs.insert(r.to_vec(), points.into_iter().map(|(m, p)| (m.to_string(), value_of(metric, p))).collect());
    }
    Ok(compute(&e, &inputs).into_iter().filter_map(|(m, v)| Some((m.parse().ok()?, v))).collect())
}

struct Check<'a> {
    app: &'a AppState,
    config: &'a AlertConfig,
    ops: &'a Ops,
    cache: Cache,
}

impl Check<'_> {
    async fn window(&mut self, rule: &Rule, domain: &str, end_minute: i64) -> anyhow::Result<Option<Vec<f64>>> {
        if rule.source == "system" && rule.target == "offline" {
            let down = crate::cluster::nodes(self.app).iter().filter(|n| !n.alive && matches(&rule.kind, &n.node_id)).count();
            return Ok(Some(vec![down as f64; rule.minutes as usize]));
        }
        if rule.source == "business"
            && let Some(item) = self.ops.business_item(domain, &rule.target).filter(|i| !i.expression.is_empty())
        {
            let mut values = Vec::new();
            let mut hours: HashMap<i64, BTreeMap<u32, f64>> = HashMap::new();
            for m in end_minute - i64::from(rule.minutes)..end_minute {
                let hour = m.div_euclid(60);
                if let std::collections::hash_map::Entry::Vacant(v) = hours.entry(hour) {
                    v.insert(custom_minutes(self.app, &mut self.cache, item, hour).await?);
                }
                if let Some(v) = hours[&hour].get(&(m.rem_euclid(60) as u32)) {
                    values.push(*v);
                }
            }
            return Ok((!values.is_empty()).then_some(values));
        }
        let stored = if rule.source == "system" { STATE_DOMAIN } else { domain };
        let (config, ops) = (self.config, self.ops);
        let skip = |name: &str| match rule.source.as_str() {
            "exception" => config.excluded(domain, name),
            "problem" => is_exception(&rule.kind) && config.excluded(domain, name),
            "business" => ops.business_item(domain, name).is_some_and(|i| !i.alarm),
            _ => false,
        };
        let mut values = Vec::new();
        let ratio = matches!(rule.metric.as_str(), "failPercent" | "avg") || rule.source == "heartbeat";
        let mut seen = false;
        for m in end_minute - i64::from(rule.minutes)..end_minute {
            let state = load(self.app, &mut self.cache, stored, m.div_euclid(60)).await?;
            let metric = if rule.source == "heartbeat" { "avg" } else { rule.metric.as_str() };
            match point_at(rule, state, m.rem_euclid(60) as u32, &skip) {
                Some(p) => {
                    seen = true;
                    values.push(value_of(metric, p));
                }
                None if ratio => {}
                None => values.push(0.0),
            }
        }
        Ok((seen || !ratio).then_some(values).filter(|v| ratio || !v.is_empty()))
    }

    /// 基线取配置的前若干天同一分钟的加权平均；一天数据都没有时为空。
    async fn baseline(&mut self, rule: &Rule, domain: &str, end_minute: i64, len: usize) -> anyhow::Result<Vec<f64>> {
        let uses = matches!(rule.condition.as_str(), "rise" | "drop" | "riseVal" | "dropVal") || (rule.condition == "expr" && rule.expression.contains("base"));
        if !uses {
            return Ok(Vec::new());
        }
        let (mut sum, mut total) = (vec![0.0; len], 0.0);
        for (d, w) in self.ops.weights() {
            let shift = d * 1440;
            let (kind, stored) = if rule.source == "system" { (ReportKind::State, STATE_DOMAIN) } else { (ReportKind::Series, domain) };
            if self.app.reports.hours_in(kind, stored, (end_minute - shift - 60) / 60, (end_minute - shift) / 60 + 1).await?.is_empty() {
                continue;
            }
            if let Some(past) = self.window(rule, domain, end_minute - shift).await?
                && past.len() == len
            {
                sum.iter_mut().zip(past).for_each(|(s, v)| *s += v * w);
                total += w;
            }
        }
        Ok(if total == 0.0 { Vec::new() } else { sum.iter().map(|s| s / total).collect() })
    }

    async fn test(&mut self, rule: &Rule, domain: &str, end_minute: i64) -> anyhow::Result<Option<(String, f64)>> {
        for (level, subs) in rule.branches() {
            let mut first = None;
            for s in &subs {
                let Some(values) = self.window(s, domain, end_minute).await? else {
                    first = None;
                    break;
                };
                let base = self.baseline(s, domain, end_minute, values.len()).await?;
                let Some(v) = judge(s, &values, &base) else {
                    first = None;
                    break;
                };
                first.get_or_insert(v);
            }
            if let Some(v) = first {
                return Ok(Some((level, v)));
            }
        }
        Ok(None)
    }
}

/// 还没恢复的告警。存进 `cat_config`，换节点执行时也能发出恢复通知。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Active {
    record: AlertRecord,
    last_ms: i64,
    recover_minutes: u32,
    channels: Vec<String>,
}

pub type Firing = BTreeMap<String, Active>;

/// 检查 `end_ms` 之前的完整分钟。
pub async fn check(app: &AppState, end_ms: i64) -> anyhow::Result<usize> {
    crate::cluster::record_state(app, end_ms);
    let config = app.alerts();
    let ops = app.ops();
    let rules: Vec<&Rule> = config.rules.iter().filter(|r| r.enabled).collect();
    let before = app.db.load_config("firing").await?.unwrap_or_else(|| "{}".into());
    let mut active: Firing = serde_json::from_str(&before).unwrap_or_default();
    if rules.is_empty() && config.exceptions.is_empty() && active.is_empty() {
        return Ok(0);
    }
    let end_minute = end_ms / 60_000;
    let now = local(app, end_ms);
    use chrono::Timelike;
    let of_day = now.hour() * 60 + now.minute();
    let hour = hour_of(end_ms);
    let domains = app.reports.domains_in(hour - 1, hour + 1).await;

    let mut work: Vec<(Rule, String)> = Vec::new();
    for rule in rules.into_iter().filter(|r| r.active(of_day)) {
        if rule.source == "system" {
            work.push((rule.clone(), "cat".into()));
        } else if any(&rule.domain) {
            work.extend(domains.iter().map(|d| (rule.clone(), d.clone())));
        } else {
            work.push((rule.clone(), rule.domain.clone()));
        }
    }
    for d in &domains {
        work.extend(config.exception_rules(d).into_iter().map(|r| (r, d.clone())));
    }
    work.sort_by_key(|(r, _)| std::cmp::Reverse(r.priority));

    let mut checker = Check { app, config: &config, ops: &ops, cache: Cache::new() };
    let mut taken: BTreeSet<(String, String)> = BTreeSet::new();
    let mut firing_now = BTreeSet::new();
    let mut fired = 0;
    for (rule, domain) in work {
        if !rule.group.is_empty() && taken.contains(&(rule.group.clone(), domain.clone())) {
            continue;
        }
        let Some((level, value)) = checker.test(&rule, &domain, end_minute).await? else { continue };
        if !rule.group.is_empty() {
            taken.insert((rule.group.clone(), domain.clone()));
        }
        let name: String = rule.name.chars().take(120).collect();
        let key = format!("{name}\u{1f}{domain}");
        firing_now.insert(key.clone());
        let policy = config.policy(&rule.source, &domain, &level);
        let cooldown = policy.and_then(|p| p.suspend_minutes).unwrap_or(rule.cooldown_minutes);
        let recover = policy.and_then(|p| p.recover_minutes).unwrap_or(rule.recover_minutes);
        if let Some(a) = active.get_mut(&key) {
            a.last_ms = end_ms;
        }
        let since = now - chrono::Duration::minutes(i64::from(cooldown.max(1)));
        // 升级到 error 时不受 warning 的静默期限制。
        let recent: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM alert_record WHERE rule_name=? AND domain=? AND alert_time>? AND level<>'recovered' AND (level='error' OR level=?) AND del_flag=0",
        )
        .bind(&name)
        .bind(&domain)
        .bind(since)
        .bind(&level)
        .fetch_one(&app.db.pool)
        .await?;
        if recent > 0 {
            continue;
        }
        let condition = if rule.condition == "expr" {
            rule.expression.clone()
        } else if level != rule.level {
            format!("{level} 级条件")
        } else {
            let shown = if rule.source == "exception" { rule.threshold + 0.5 } else { rule.threshold };
            format!("{} {shown}", rule.condition)
        };
        let more = if rule.and.is_empty() { String::new() } else { format!(" 及另外 {} 个条件", rule.and.len()) };
        let content = format!("{domain} {} {}/{} 最近 {} 分钟 {} = {:.2}，满足 {condition}{more}", rule.source, rule.kind, rule.target, rule.minutes, rule.metric, value);
        let mut record = AlertRecord {
            rule_name: name,
            source: rule.source.clone(),
            level: level.clone(),
            domain: domain.clone(),
            alert_time: now.format("%Y-%m-%dT%H:%M:%S").to_string(),
            alert_value: value,
            content: content.chars().take(1000).collect(),
            delivery: String::new(),
        };
        let entry = Active { record: record.clone(), last_ms: end_ms, recover_minutes: recover, channels: rule.channels.clone() };
        record.delivery = notify(app, &entry, &level, &record).await;
        save(&app.db, &record, now).await?;
        if recover > 0 {
            active.insert(key, entry);
        }
        fired += 1;
    }

    let done: Vec<String> =
        active.iter().filter(|(k, a)| !firing_now.contains(*k) && end_ms - a.last_ms >= i64::from(a.recover_minutes) * 60_000).map(|(k, _)| k.clone()).collect();
    for key in done {
        let Some(a) = active.remove(&key) else { continue };
        let mut record = AlertRecord {
            level: RECOVERED.into(),
            alert_time: now.format("%Y-%m-%dT%H:%M:%S").to_string(),
            content: format!("{} {} 告警已恢复，连续 {} 分钟未再触发", a.record.domain, a.record.rule_name, a.recover_minutes).chars().take(1000).collect(),
            ..a.record.clone()
        };
        record.delivery = notify(app, &a, &a.record.level, &record).await;
        save(&app.db, &record, now).await?;
    }
    let after = serde_json::to_string(&active)?;
    if after != before {
        app.db.save_config("firing", &after).await?;
    }
    Ok(fired)
}

pub fn local(app: &AppState, ms: i64) -> NaiveDateTime {
    chrono::DateTime::from_timestamp_millis(ms).unwrap_or_default().with_timezone(&app.settings.timezone).naive_local()
}

pub async fn save(db: &Database, r: &AlertRecord, at: NaiveDateTime) -> anyhow::Result<()> {
    let sql = "INSERT INTO alert_record(rule_name,source,level,domain,alert_time,alert_value,content,delivery) VALUES(?,?,?,?,?,?,?,?)";
    sqlx::query(sql)
        .bind(&r.rule_name)
        .bind(&r.source)
        .bind(&r.level)
        .bind(&r.domain)
        .bind(at)
        .bind(r.alert_value)
        .bind(&r.content)
        .bind(&r.delivery)
        .execute(&db.pool)
        .await?;
    Ok(())
}

pub async fn run_forever(app: AppState) {
    loop {
        tokio::time::sleep(app.settings.alert_interval).await;
        if crate::cluster::leads(&app, "alarm")
            && let Err(error) = check(&app, now_ms()).await
        {
            tracing::warn!("检查告警失败: {error:#}");
        }
    }
}

pub fn bounds(app: &AppState, from: i64, to: i64) -> (NaiveDateTime, NaiveDateTime) {
    (period_datetime(from, app.settings.timezone), period_datetime(to, app.settings.timezone))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conditions() {
        assert_eq!(evaluate("max", 5.0, &[6.0, 7.0], &[]), Some(7.0));
        assert_eq!(evaluate("max", 5.0, &[4.0, 7.0], &[]), None);
        assert_eq!(evaluate("min", 5.0, &[4.0], &[]), Some(4.0));
        assert_eq!(evaluate("sum", 10.0, &[6.0, 7.0], &[]), Some(13.0));
        assert_eq!(evaluate("sumMin", 10.0, &[1.0], &[]), Some(1.0));
        assert_eq!(evaluate("rise", 50.0, &[20.0], &[10.0]), Some(20.0));
        assert_eq!(evaluate("drop", 50.0, &[4.0], &[10.0]), Some(4.0));
        assert_eq!(evaluate("drop", 50.0, &[4.0], &[]), None);
        assert_eq!(evaluate("fluctuateUp", 50.0, &[10.0, 20.0], &[]), Some(20.0));
        assert_eq!(evaluate("fluctuateDown", 50.0, &[10.0, 2.0], &[]), Some(2.0));
    }

    #[test]
    fn custom_template_escapes() {
        let c = Channel { format: "custom".into(), template: r#"{"to":"${receiver}","body":"${content}"}"#.into(), ..Default::default() };
        let r = AlertRecord {
            rule_name: "r".into(),
            source: "event".into(),
            level: "error".into(),
            domain: "d".into(),
            alert_time: String::new(),
            alert_value: 1.0,
            content: "a\"b".into(),
            delivery: String::new(),
        };
        let body: Value = serde_json::from_str(&payload(&c, &r, "x").1).unwrap();
        assert_eq!(body, json!({"to": "x", "body": "a\"b"}));
    }
}
