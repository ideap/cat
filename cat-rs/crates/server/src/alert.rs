//! 内置告警。按分钟曲线检查最近几个完整分钟，通过 HTTP 通道通知。原版 CAT 的邮件、短信、微信也是 HTTP 网关。
use std::collections::HashMap;

use chrono::NaiveDateTime;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::app::AppState;
use crate::cluster::is_leader;
use crate::db::Database;
use crate::report::aggregator::HourState;
use crate::report::extended::{Point, add_point};
use crate::report::model::ReportKind;
use crate::time::{hour_of, now_ms, period_datetime};

const SOURCES: [&str; 6] = ["transaction", "event", "problem", "business", "heartbeat", "dependency"];
const METRICS: [&str; 5] = ["count", "fail", "failPercent", "avg", "sum"];
const CONDITIONS: [&str; 8] = ["max", "min", "sum", "sumMin", "rise", "drop", "fluctuateUp", "fluctuateDown"];

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct AlertConfig {
    pub rules: Vec<Rule>,
    pub channels: Vec<Channel>,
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
    pub target: String,
    pub metric: String,
    pub condition: String,
    pub threshold: f64,
    pub minutes: u32,
    pub level: String,
    pub cooldown_minutes: u32,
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
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Channel {
    pub name: String,
    pub enabled: bool,
    pub url: String,
    /// json / wecom / dingtalk / feishu / custom
    pub format: String,
    /// `custom` 的请求体模板，可用 `${title}`、`${content}`、`${receiver}`、`${domain}`、`${type}`。
    pub template: String,
    pub receiver: String,
}

impl Default for Channel {
    fn default() -> Self {
        Self { name: String::new(), enabled: true, url: String::new(), format: "json".into(), template: String::new(), receiver: String::new() }
    }
}

impl AlertConfig {
    pub fn validate(&self) -> Result<(), String> {
        for (i, r) in self.rules.iter().enumerate() {
            let bad = |why: &str| Err(format!("规则「{}」: {why}", r.name));
            if r.name.trim().is_empty() || r.name.chars().count() > 100 || self.rules[..i].iter().any(|o| o.name == r.name) {
                return bad("名称为空、过长或重复");
            }
            if !SOURCES.contains(&r.source.as_str()) || !METRICS.contains(&r.metric.as_str()) || !CONDITIONS.contains(&r.condition.as_str()) {
                return bad("来源、指标或条件不支持");
            }
            if !matches!(r.level.as_str(), "warning" | "error") {
                return bad("级别只能是 warning 或 error");
            }
            if !(1..=60).contains(&r.minutes) || r.cooldown_minutes > 1440 {
                return bad("持续分钟数需在 1 到 60 之间，静默不超过 1440 分钟");
            }
            if r.condition.starts_with("fluctuate") && r.minutes < 2 {
                return bad("波动条件至少需要 2 分钟");
            }
        }
        for c in &self.channels {
            let url_ok = reqwest::Url::parse(&c.url).is_ok_and(|u| matches!(u.scheme(), "http" | "https") && u.host().is_some());
            if c.name.trim().is_empty() || !url_ok {
                return Err(format!("通道「{}」: 需要名称和合法的 http(s) 地址", c.name));
            }
            if !matches!(c.format.as_str(), "json" | "wecom" | "dingtalk" | "feishu" | "custom") || (c.format == "custom" && c.template.trim().is_empty()) {
                return Err(format!("通道「{}」: 格式不支持或缺少模板", c.name));
            }
        }
        Ok(())
    }
}

fn matches(pattern: &str, value: &str) -> bool {
    pattern.is_empty() || pattern == "*" || pattern == value
}

fn any(pattern: &str) -> bool {
    pattern.is_empty() || pattern == "*"
}

/// 规则在某一分钟的合计。没有数据时返回 `None`。
fn point_at(rule: &Rule, state: &HourState, minute: u32) -> Option<Point> {
    let by_type = matches!(rule.source.as_str(), "transaction" | "event") && any(&rule.target);
    let group = if by_type { format!("{}Type", rule.source) } else { rule.source.clone() };
    let mut total: Option<Point> = None;
    for ((g, kind, name), (gauge, points)) in &state.extra.series {
        if *g != group || !matches(&rule.kind, kind) || !matches(&rule.target, name) {
            continue;
        }
        if let Some(p) = points.get(&minute) {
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

fn value_of(metric: &str, p: Point) -> f64 {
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
        "fluctuateUp" => (values.len() > 1 && all(&|i, v| i == 0 || change(v, values[i - 1]) > threshold), last),
        "fluctuateDown" => (values.len() > 1 && all(&|i, v| i == 0 || -change(v, values[i - 1]) > threshold), last),
        _ => (false, last),
    };
    hit.then_some(shown)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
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
    let title = format!("[CAT {}] {}", r.level, r.title());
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
            let vars = [("${title}", title.as_str()), ("${content}", &r.content), ("${receiver}", receiver), ("${domain}", &r.domain), ("${type}", &r.source)];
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
}

pub async fn deliver(app: &AppState, c: &Channel, r: &AlertRecord) -> Result<(), String> {
    let contact = app.ops().project(&r.domain).map(|p| p.contact.clone()).unwrap_or_default();
    let receiver = if c.receiver.is_empty() { contact } else { c.receiver.clone() };
    let (is_json, body) = payload(c, r, &receiver);
    let kind = if is_json { "application/json" } else { "application/x-www-form-urlencoded" };
    let response = app.cluster.client.post(&c.url).header("content-type", kind).body(body).send().await;
    match response {
        Ok(resp) if resp.status().is_success() => Ok(()),
        Ok(resp) => Err(format!("HTTP {}", resp.status().as_u16())),
        // 地址里常有密钥，不带进结果。
        Err(e) => Err(e.without_url().to_string()),
    }
}

async fn window(app: &AppState, cache: &mut HashMap<(String, i64), HourState>, rule: &Rule, domain: &str, end_minute: i64) -> anyhow::Result<Option<Vec<f64>>> {
    let mut values = Vec::new();
    let ratio = matches!(rule.metric.as_str(), "failPercent" | "avg") || rule.source == "heartbeat";
    let mut seen = false;
    for m in end_minute - i64::from(rule.minutes)..end_minute {
        let hour = m.div_euclid(60);
        let key = (domain.to_owned(), hour);
        if !cache.contains_key(&key) {
            let state = app.reports.snapshot(ReportKind::Series, domain, hour).await?;
            cache.insert(key.clone(), state);
        }
        let state = &cache[&key];
        let metric = if rule.source == "heartbeat" { "avg" } else { rule.metric.as_str() };
        match point_at(rule, state, m.rem_euclid(60) as u32) {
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

/// 检查 `end_ms` 之前的完整分钟。
pub async fn check(app: &AppState, end_ms: i64) -> anyhow::Result<usize> {
    let config = app.alerts();
    let rules: Vec<&Rule> = config.rules.iter().filter(|r| r.enabled).collect();
    if rules.is_empty() {
        return Ok(0);
    }
    let tz = app.settings.timezone;
    // 集群中其他节点的数据要等落库，窗口相应后移。
    let delay = if app.db.clustered() { app.settings.flush_interval.as_millis() as i64 } else { 0 };
    let end_minute = (end_ms - delay) / 60_000;
    let now = chrono::DateTime::from_timestamp_millis(end_ms).expect("now within range").with_timezone(&tz).naive_local();
    let hour = hour_of(end_ms);
    let domains = app.reports.domains_in(hour - 1, hour + 1).await;
    let mut cache = HashMap::new();
    let mut fired = 0;
    for rule in rules {
        let targets = if any(&rule.domain) { domains.clone() } else { vec![rule.domain.clone()] };
        for domain in targets {
            let Some(values) = window(app, &mut cache, rule, &domain, end_minute).await? else { continue };
            let baseline = if matches!(rule.condition.as_str(), "rise" | "drop") {
                // 基线取前 7 天同一分钟的平均；一天数据都没有时不判断。
                let mut sum = vec![0.0; values.len()];
                let mut days = 0;
                for d in 1..=7 {
                    let shift = d * 1440;
                    if app.reports.hours_in(ReportKind::Series, &domain, (end_minute - shift - 60) / 60, (end_minute - shift) / 60 + 1).await?.is_empty() {
                        continue;
                    }
                    if let Some(past) = window(app, &mut cache, rule, &domain, end_minute - shift).await?
                        && past.len() == values.len()
                    {
                        sum.iter_mut().zip(past).for_each(|(s, v)| *s += v);
                        days += 1;
                    }
                }
                if days == 0 { Vec::new() } else { sum.iter().map(|s| s / f64::from(days)).collect() }
            } else {
                Vec::new()
            };
            let Some(value) = evaluate(&rule.condition, rule.threshold, &values, &baseline) else { continue };
            let since = now - chrono::Duration::minutes(i64::from(rule.cooldown_minutes.max(1)));
            let recent: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM alert_record WHERE rule_name=? AND domain=? AND alert_time>? AND del_flag=0")
                .bind(&rule.name)
                .bind(&domain)
                .bind(since)
                .fetch_one(&app.db.pool)
                .await?;
            if recent > 0 {
                continue;
            }
            let content = format!(
                "{domain} {} {}/{} 最近 {} 分钟 {} = {:.2}，满足 {} {}",
                rule.source, rule.kind, rule.target, rule.minutes, rule.metric, value, rule.condition, rule.threshold
            );
            let mut record = AlertRecord {
                rule_name: rule.name.clone(),
                source: rule.source.clone(),
                level: rule.level.clone(),
                domain: domain.clone(),
                alert_time: now.format("%Y-%m-%dT%H:%M:%S").to_string(),
                alert_value: value,
                content: content.chars().take(1000).collect(),
                delivery: String::new(),
            };
            let mut results = Vec::new();
            for c in config.channels.iter().filter(|c| c.enabled) {
                results.push(match deliver(app, c, &record).await {
                    Ok(()) => format!("{}: ok", c.name),
                    Err(e) => {
                        tracing::warn!(channel = c.name, "告警发送失败: {e}");
                        format!("{}: {e}", c.name)
                    }
                });
            }
            record.delivery = results.join("; ").chars().take(500).collect();
            save(&app.db, &record, now).await?;
            fired += 1;
        }
    }
    Ok(fired)
}

async fn save(db: &Database, r: &AlertRecord, at: NaiveDateTime) -> anyhow::Result<()> {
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
        if is_leader(&app)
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
