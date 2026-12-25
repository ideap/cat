use chrono::{DateTime, Datelike, NaiveDateTime, TimeZone, Utc};
use chrono_tz::Tz;

pub const HOUR_MS: i64 = 3_600_000;

pub fn now_ms() -> i64 {
    Utc::now().timestamp_millis()
}

pub fn hour_of(ms: i64) -> i64 {
    ms.div_euclid(HOUR_MS)
}

/// 写入 MySQL 的 `period`：该小时起点在 `tz` 的本地时间。
pub fn period_datetime(hour: i64, tz: Tz) -> NaiveDateTime {
    DateTime::from_timestamp_millis(hour * HOUR_MS).expect("hour within chrono range").with_timezone(&tz).naive_local()
}

pub fn period_text(hour: i64, tz: Tz) -> String {
    period_datetime(hour, tz).format("%Y-%m-%dT%H:%M").to_string()
}

/// 返回 epoch hour。年份限制为四位，因为 MySQL DATETIME 和固定 16 字符的 `period` 都表示不了更大的年份。
pub fn parse_period(text: &str, tz: Tz) -> Option<i64> {
    let local = NaiveDateTime::parse_from_str(text, "%Y-%m-%dT%H:%M").or_else(|_| NaiveDateTime::parse_from_str(text, "%Y-%m-%dT%H:%M:%S%.f")).ok()?;
    if !(1000..=9999).contains(&local.year()) {
        return None;
    }
    Some(hour_of(tz.from_local_datetime(&local).earliest()?.timestamp_millis()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono_tz::{America::New_York, Asia::Shanghai, UTC};

    #[test]
    fn hours_floor_towards_the_past() {
        assert_eq!(hour_of(1_798_164_166_000), 499_490);
        assert_eq!(hour_of(-1), -1);
    }

    #[test]
    fn period_round_trips() {
        assert_eq!(period_text(499_490, Shanghai), "2026-12-25T10:00");
        for tz in [Shanghai, UTC, New_York] {
            for hour in 499_400..499_600 {
                assert_eq!(parse_period(&period_text(hour, tz), tz), Some(hour));
            }
        }
    }

    #[test]
    fn period_accepts_seconds_and_fractions() {
        for text in ["2026-12-25T10:00", "2026-12-25T10:00:00", "2026-12-25T10:59:59.9", "2026-12-25T10:59:59.123456789"] {
            assert_eq!(parse_period(text, Shanghai).map(|h| period_text(h, Shanghai)).as_deref(), Some("2026-12-25T10:00"), "{text}");
        }
    }

    #[test]
    fn period_rejects_invalid_text() {
        for text in ["", "2026-12-25", "2026-12-25 10:00", "2026-12-25T10", "2026-12-25T24:00", "2026-12-25T10:00Z", "+262142-12-31T23:00", "0001-01-01T00:00"] {
            assert_eq!(parse_period(text, Shanghai), None, "{text}");
        }
        // 夏令时跳过的那个小时不存在。
        assert_eq!(parse_period("2026-03-08T02:30", New_York), None);
    }
}
