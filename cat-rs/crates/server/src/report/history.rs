//! 天、周、月历史报表。已结束且不再接受迟到数据的周期由后台合并进 `history_report`，其余在查询时合并。
use std::collections::{BTreeMap, HashSet};

use chrono::{Datelike, Days, Months, NaiveDate, TimeZone};
use chrono_tz::Tz;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::aggregator::HourState;
use super::extended::{Point, add_point};
use super::model::{NamedStat, ReportKind};
use super::service::{ReportService, StateKey, absorb};
use crate::time::{hour_of, now_ms, period_datetime, period_text};

const MAX_TREND_KEYS: usize = 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Span {
    Hour,
    Day,
    Week,
    Month,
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
        }
    }

    /// 包含 `hour` 的周期 `[start, end)`。周从周一开始。
    pub fn bounds(self, hour: i64, tz: Tz) -> (i64, i64) {
        let date = period_datetime(hour, tz).date();
        let (start, end) = match self {
            Self::Hour => return (hour, hour + 1),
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
        }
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
        ReportKind::Heartbeat | ReportKind::Series => {}
    }
    out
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
    /// 曲线。`key` 为 `None` 时业务指标返回全部，其余只返回总体。
    pub fn trend(&self, kind: ReportKind, key: Option<&str>) -> Value {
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
        if let Some(found) = self.stored(span, kind, domain, start).await? {
            return Ok(found);
        }
        self.build(span, kind, domain, start, end).await
    }

    async fn stored(&self, span: Span, kind: ReportKind, domain: &str, start: i64) -> anyhow::Result<Option<Merged>> {
        let Some(content) = self.db().load_history(kind.as_str(), domain, span.as_str(), start).await? else { return Ok(None) };
        let mut state = HourState::default();
        match (state.absorb(kind, &content), serde_json::from_str::<Stored>(&content)) {
            (Ok(()), Ok(stored)) => Ok(Some(Merged { state, stored })),
            _ => {
                tracing::error!(domain, start, "历史报表无法解析，改为从小时报表合并");
                Ok(None)
            }
        }
    }

    async fn build(&self, span: Span, kind: ReportKind, domain: &str, start: i64, end: i64) -> anyhow::Result<Merged> {
        let tz = self.tz();
        let mut state = HourState::default();
        let mut trends = Trends::new();
        let mut buckets = Vec::new();
        let merge = |state: &mut HourState, trends: &mut Trends, part: &HourState, hour: i64, bucket: &str| {
            for (key, gauge, p) in points_of(part, kind) {
                merge_into(trends, key, gauge, bucket, p);
            }
            let key = StateKey { domain: domain.to_owned(), hour };
            absorb(state, &key, kind.as_str(), &part.content(kind, domain, "", true).to_string());
        };
        if span == Span::Day {
            buckets.extend((start..end).map(|h| period_text(h, tz)));
            for hour in self.hours_in(kind, domain, start, end).await? {
                let part = self.snapshot(kind, domain, hour).await?;
                merge(&mut state, &mut trends, &part, hour, &period_text(hour, tz));
            }
        } else {
            let mut days = Vec::new();
            let mut day = start;
            while day < end {
                let (_, next) = Span::Day.bounds(day, tz);
                days.push((day, next));
                buckets.push(period_text(day, tz));
                day = next;
            }
            for (day, next) in days.into_iter().rev() {
                let part = match self.stored(Span::Day, kind, domain, day).await? {
                    Some(found) => found.state,
                    None => {
                        let mut total = HourState::default();
                        for hour in self.hours_in(kind, domain, day, next).await? {
                            let key = StateKey { domain: domain.to_owned(), hour };
                            let hour_state = self.snapshot(kind, domain, hour).await?;
                            absorb(&mut total, &key, kind.as_str(), &hour_state.content(kind, domain, "", true).to_string());
                        }
                        total
                    }
                };
                merge(&mut state, &mut trends, &part, day, &period_text(day, tz));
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
            let Some(kind) = ReportKind::parse(name).filter(|k| *k != ReportKind::Series) else { continue };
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
