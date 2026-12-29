//! 天、周、月历史报表。已结束且不再接受迟到数据的周期由后台合并进 `history_report`，其余在查询时合并。
use std::collections::{BTreeMap, HashSet};

use chrono::{Datelike, Days, Months, NaiveDate, TimeZone};
use chrono_tz::Tz;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::aggregator::HourState;
use super::extended::{Point, add_point, heartbeat_values};
use super::model::{NamedStat, ReportKind};
use super::service::{ReportService, StateKey, absorb};
use crate::time::{hour_of, now_ms, period_datetime, period_text};

const MAX_TREND_KEYS: usize = 100_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Span {
    Hour,
    Day,
    Week,
    Month,
    /// 自定义范围，不落库。
    Custom,
}

impl Span {
    pub const HISTORY: [Self; 3] = [Self::Day, Self::Week, Self::Month];

    pub fn parse(text: Option<&str>) -> Option<Self> {
        match text.unwrap_or_default() {
            "" | "hour" => Some(Self::Hour),
            "day" => Some(Self::Day),
            "week" => Some(Self::Week),
            "month" => Some(Self::Month),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Hour => "hour",
            Self::Day => "day",
            Self::Week => "week",
            Self::Month => "month",
            Self::Custom => "custom",
        }
    }

    /// 包含 `hour` 的周期 `[start, end)`。周从周一开始。
    pub fn bounds(self, hour: i64, tz: Tz) -> (i64, i64) {
        let date = period_datetime(hour, tz).date();
        let (start, end) = match self {
            Self::Hour | Self::Custom => return (hour, hour + 1),
            Self::Day => (date, date + Days::new(1)),
            Self::Week => {
                let start = date - Days::new(date.weekday().num_days_from_monday().into());
                (start, start + Days::new(7))
            }
            Self::Month => {
                let start = date.with_day(1).unwrap_or(date);
                (start, start + Months::new(1))
            }
        };
        (day_start(start, tz), day_start(end, tz))
    }
}

fn day_start(date: NaiveDate, tz: Tz) -> i64 {
    // 少数时区在午夜切换夏令时。
    (0..3).find_map(|h| tz.from_local_datetime(&date.and_hms_opt(h, 0, 0)?).earliest()).map_or(0, |t| hour_of(t.timestamp_millis()))
}

/// 每项报表的趋势，键由 [`trend_key`] 生成，空键是整份报表。
type Trends = BTreeMap<String, (bool, BTreeMap<String, Point>)>;

#[derive(Serialize, Deserialize)]
struct Stored {
    buckets: Vec<String>,
    trends: Trends,
}

pub fn trend_key(kind: &str, name: &str) -> String {
    format!("{kind}\u{1f}{name}")
}

fn named_point(s: &NamedStat) -> Point {
    [s.count as f64, s.fail as f64, s.sum_us as f64 / 1000.0]
}

/// 把一份报表拆成各项的取值：`(键, 是否 gauge, 点)`。
fn points_of(state: &HourState, kind: ReportKind) -> Vec<(String, bool, Point)> {
    let mut out = Vec::new();
    match kind {
        ReportKind::Transaction | ReportKind::Event => {
            let map = if kind == ReportKind::Transaction { &state.transactions } else { &state.events };
            for (t, names) in map {
                let mut total = [0.0; 3];
                for (n, s) in names {
                    add_point(&mut total, named_point(s), false);
                    out.push((trend_key(t, n), false, named_point(s)));
                }
                out.push((trend_key(t, "*"), false, total));
                out.push((String::new(), false, total));
            }
        }
        ReportKind::Problem => {
            for ((status, t, n), (count, _)) in &state.problems {
                let p = [*count as f64, 0.0, 0.0];
                out.push((trend_key(status, &format!("{t}:{n}")), false, p));
                out.push((String::new(), false, p));
            }
            for ((t, n), issue) in state.issues.iter().filter(|((t, _), _)| t.starts_with("long-")) {
                let p = [issue.count() as f64, 0.0, 0.0];
                out.push((trend_key(t, n), false, p));
                out.push((trend_key(t, "*"), false, p));
            }
        }
        // 心跳存成 `[采样数, 0, 总和]`，跨天合并后输出平均值。
        ReportKind::Heartbeat => {
            if state.extra.series.is_empty() {
                for h in state.heartbeats.values() {
                    out.extend(heartbeat_values(&h.data).into_iter().map(|(n, v)| (trend_key(&h.ip, &n), false, [1.0, 0.0, v])));
                }
            }
            out.extend(series_points(state, "heartbeat"));
        }
        ReportKind::State => out.extend(series_points(state, "")),
        ReportKind::Business => {
            for ((n, tags), s) in &state.metrics {
                let gauge = s.kind == "latest";
                out.push((trend_key(tags, n), gauge, if gauge { [1.0, 0.0, s.count as f64] } else { [s.count as f64, 0.0, s.sum] }));
            }
        }
        ReportKind::Cross | ReportKind::Dependency | ReportKind::Matrix | ReportKind::Storage => {
            for ((t, target, _, _, _), s) in state.links(kind) {
                out.push((trend_key(t, target), false, named_point(s)));
                out.push((trend_key(t, "*"), false, named_point(s)));
                if t != "Total" {
                    out.push((String::new(), false, named_point(s)));
                }
            }
        }
        ReportKind::Series | ReportKind::MachineSeries => {}
    }
    out
}

fn series_points<'a>(state: &'a HourState, group: &'a str) -> impl Iterator<Item = (String, bool, Point)> + 'a {
    state.extra.series.iter().filter(move |((g, ..), _)| group.is_empty() || g == group).map(|((_, t, n), (_, points))| {
        let mut total = [0.0; 3];
        for p in points.values() {
            add_point(&mut total, *p, false);
        }
        (trend_key(t, n), false, total)
    })
}

fn average(points: &BTreeMap<String, Point>) -> BTreeMap<&String, Point> {
    points.iter().map(|(k, p)| (k, [1.0, 0.0, if p[0] > 0.0 { p[2] / p[0] } else { 0.0 }])).collect()
}

fn merge_into(trends: &mut Trends, key: String, gauge: bool, bucket: &str, p: Point) {
    if !trends.contains_key(&key) && trends.len() >= MAX_TREND_KEYS && !key.is_empty() {
        return;
    }
    let points = &mut trends.entry(key).or_insert_with(|| (gauge, BTreeMap::new())).1;
    // 从新到旧合并，gauge 保留先见到的值。
    match points.get_mut(bucket) {
        Some(_) if gauge => {}
        Some(existing) => add_point(existing, p, false),
        None => {
            points.insert(bucket.to_owned(), p);
        }
    }
}

pub struct Merged {
    pub state: HourState,
    stored: Stored,
}

impl Merged {
    pub fn buckets(&self) -> &[String] {
        &self.stored.buckets
    }

    pub fn points(&self, key: &str) -> Option<&BTreeMap<String, Point>> {
        self.stored.trends.get(key).map(|(_, p)| p)
    }

    pub fn trends(&self) -> impl Iterator<Item = (&str, &str, &BTreeMap<String, Point>)> {
        self.stored.trends.iter().filter_map(|(k, (_, p))| k.split_once('\u{1f}').map(|(a, b)| (a, b, p)))
    }

    /// 一台或一组机器在所选范围内的心跳曲线。
    pub fn heartbeat(&self, ip: Option<&str>) -> Value {
        let series: Vec<_> =
            self.trends().filter(|(m, ..)| ip.is_none_or(|ip| ip == *m)).map(|(m, n, p)| json!({ "type": m, "name": n, "gauge": true, "points": average(p) })).collect();
        json!({ "buckets": self.stored.buckets, "series": series })
    }

    /// 曲线。`key` 为 `None` 时业务指标返回全部，其余只返回总体。
    pub fn trend(&self, kind: ReportKind, key: Option<&str>) -> Value {
        if kind == ReportKind::Heartbeat && key.is_none() {
            return self.heartbeat(None);
        }
        if kind == ReportKind::Heartbeat {
            let trend = key.and_then(|k| self.points(k)).map_or(json!({}), |p| json!({ "gauge": true, "points": average(p) }));
            return json!({ "buckets": self.stored.buckets, "trend": trend });
        }
        let pick = |k: &str| self.stored.trends.get(k).map_or(json!({}), |(g, p)| json!({ "gauge": g, "points": p }));
        if kind == ReportKind::Business && key.is_none() {
            let series: Vec<_> = self
                .stored
                .trends
                .iter()
                .filter_map(|(k, (g, p))| {
                    let (tags, name) = k.split_once('\u{1f}')?;
                    Some(json!({ "type": tags, "name": name, "gauge": g, "points": p }))
                })
                .collect();
            return json!({ "buckets": self.stored.buckets, "series": series });
        }
        json!({ "buckets": self.stored.buckets, "trend": pick(key.unwrap_or_default()) })
    }
}

impl ReportService {
    /// 合并 `[start, end)`。周和月按天取数，天按小时取数。
    pub async fn merged(&self, span: Span, kind: ReportKind, domain: &str, start: i64, end: i64) -> anyhow::Result<Merged> {
        if span == Span::Hour {
            return Ok(Merged { state: self.snapshot(kind, domain, start).await?, stored: Stored { buckets: Vec::new(), trends: Trends::new() } });
        }
        if span != Span::Custom
            && let Some(found) = self.stored(span, kind, domain, start).await?
        {
            return Ok(found);
        }
        self.build(span, kind, domain, start, end).await
    }

    async fn stored(&self, span: Span, kind: ReportKind, domain: &str, start: i64) -> anyhow::Result<Option<Merged>> {
        let Some(content) = self.db().load_history(kind.as_str(), domain, span.as_str(), start).await? else { return Ok(None) };
        let mut state = HourState::default();
        match (state.absorb(kind, &content), serde_json::from_str::<Stored>(&content)) {
            // 旧版本生成的心跳历史没有曲线，重新合并。
            (Ok(()), Ok(stored))
                if kind == ReportKind::Heartbeat && stored.trends.is_empty() && state.heartbeats.values().any(|h| !heartbeat_values(&h.data).is_empty()) =>
            {
                Ok(None)
            }
            (Ok(()), Ok(stored)) => Ok(Some(Merged { state, stored })),
            _ => {
                tracing::error!(domain, start, "历史报表无法解析，改为从小时报表合并");
                Ok(None)
            }
        }
    }

    async fn build(&self, span: Span, kind: ReportKind, domain: &str, start: i64, end: i64) -> anyhow::Result<Merged> {
        self.build_for(span, kind, domain, start, end, None).await
    }

    async fn part(&self, kind: ReportKind, domain: &str, hour: i64) -> anyhow::Result<HourState> {
        if kind == ReportKind::Heartbeat {
            let mut state = self.snapshot_of(&[kind, ReportKind::Series], domain, hour).await?;
            state.extra.series.retain(|(g, ..), _| g == "heartbeat");
            return Ok(state);
        }
        self.snapshot(kind, domain, hour).await
    }

    /// `machines` 给出时只合并这些机器，历史曲线也就只含这些机器。
    pub async fn build_for(&self, span: Span, kind: ReportKind, domain: &str, start: i64, end: i64, machines: Option<&[String]>) -> anyhow::Result<Merged> {
        let tz = self.tz();
        let mut state = HourState::default();
        let mut trends = Trends::new();
        let mut buckets = Vec::new();
        let fold = |into: &mut HourState, part: &mut HourState| {
            // 线程的分钟分布只在单小时内有意义。
            for issue in part.issues.values_mut().chain(part.machines.values_mut().flat_map(|m| m.issues.values_mut())) {
                issue.threads.clear();
            }
            let key = StateKey { domain: domain.to_owned(), hour: start };
            absorb(into, &key, kind.as_str(), &part.content(kind, domain, "", true).to_string());
        };
        let mut merge = |mut part: Vec<(String, bool, Point)>, mut content: HourState, bucket: &str| {
            if let Some(machines) = machines {
                content = content.only(machines, kind);
                part = points_of(&content, kind);
            }
            for (key, gauge, p) in part {
                merge_into(&mut trends, key, gauge, bucket, p);
            }
            fold(&mut state, &mut content);
        };
        if span == Span::Day || (span == Span::Custom && end - start <= 48) {
            buckets.extend((start..end).map(|h| period_text(h, tz)));
            for hour in self.hours_in(kind, domain, start, end).await? {
                let part = self.part(kind, domain, hour).await?;
                merge(points_of(&part, kind), part, &period_text(hour, tz));
            }
        } else {
            let mut days = Vec::new();
            let mut day = start;
            while day < end {
                let next = Span::Day.bounds(day, tz).1.min(end);
                days.push((day, next));
                buckets.push(period_text(day, tz));
                day = next;
            }
            for (day, next) in days.into_iter().rev() {
                let whole = Span::Day.bounds(day, tz) == (day, next);
                let stored = if whole { self.stored(Span::Day, kind, domain, day).await? } else { None };
                let (points, content) = match stored {
                    Some(found) if matches!(kind, ReportKind::Heartbeat | ReportKind::State) => {
                        let points = found.stored.trends.into_iter().map(|(key, (gauge, points))| {
                            let mut total = [0.0; 3];
                            points.into_values().for_each(|p| add_point(&mut total, p, gauge));
                            (key, gauge, total)
                        });
                        (points.collect(), found.state)
                    }
                    Some(found) => (points_of(&found.state, kind), found.state),
                    None => {
                        let (mut total, mut points) = (HourState::default(), Vec::new());
                        for hour in self.hours_in(kind, domain, day, next).await? {
                            let mut part = self.part(kind, domain, hour).await?;
                            points.extend(points_of(&part, kind));
                            fold(&mut total, &mut part);
                        }
                        (points, total)
                    }
                };
                merge(points, content, &period_text(day, tz));
            }
        }
        Ok(Merged { state, stored: Stored { buckets, trends } })
    }

    /// 为已定稿的周期生成历史报表。`force` 为真时重新生成。
    pub async fn build_history(&self, span: Span, start: i64, end: i64, domain: Option<&str>, force: bool) -> anyhow::Result<usize> {
        let mut keys: HashSet<(String, String)> = self.db().hourly_keys(start, end).await?.into_iter().collect();
        if span != Span::Day {
            let mut day = start;
            while day < end {
                keys.extend(self.db().history_keys("day", day).await?);
                day = Span::Day.bounds(day, self.tz()).1;
            }
        }
        let done: HashSet<_> = if force { HashSet::new() } else { self.db().history_keys(span.as_str(), start).await?.into_iter().collect() };
        let mut built = 0;
        for (d, name) in keys.difference(&done) {
            let Some(kind) = ReportKind::parse(name).filter(|k| k.has_history()) else { continue };
            if domain.is_some_and(|only| only != d) {
                continue;
            }
            let merged = self.build(span, kind, d, start, end).await?;
            let mut content = merged.state.content(kind, d, &period_text(start, self.tz()), true);
            if let (Value::Object(all), Value::Object(extra)) = (&mut content, serde_json::to_value(&merged.stored)?) {
                all.extend(extra);
            }
            self.db().save_history(name, d, span.as_str(), start, &content.to_string()).await?;
            built += 1;
        }
        Ok(built)
    }

    /// 生成最近已定稿的天、周、月报表。
    pub async fn run_history_job(&self, late_hours: i64) -> anyhow::Result<usize> {
        let settled = hour_of(now_ms()) - late_hours;
        let mut built = 0;
        let (today, _) = Span::Day.bounds(settled, self.tz());
        for back in 1..=3 {
            let (start, end) = Span::Day.bounds(today - back * 24 + 12, self.tz());
            built += self.build_history(Span::Day, start, end, None, false).await?;
        }
        for span in [Span::Week, Span::Month] {
            let (current, _) = span.bounds(settled, self.tz());
            let (start, end) = span.bounds(current - 12, self.tz());
            built += self.build_history(span, start, end, None, false).await?;
        }
        Ok(built)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::time::parse_period;
    use chrono_tz::Asia::Shanghai;

    #[test]
    fn spans_follow_the_calendar() {
        let hour = parse_period("2026-12-29T10:00", Shanghai).unwrap();
        let text = |span: Span| {
            let (a, b) = span.bounds(hour, Shanghai);
            (period_text(a, Shanghai), period_text(b, Shanghai))
        };
        assert_eq!(text(Span::Day), ("2026-12-29T00:00".into(), "2026-12-30T00:00".into()));
        assert_eq!(text(Span::Week), ("2026-12-28T00:00".into(), "2027-01-04T00:00".into()));
        assert_eq!(text(Span::Month), ("2026-12-01T00:00".into(), "2027-01-01T00:00".into()));
    }
}
