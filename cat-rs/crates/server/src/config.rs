use std::collections::HashSet;
use std::fmt::Display;
use std::net::Ipv4Addr;
use std::num::{NonZeroU16, NonZeroU32, NonZeroU64};
use std::path::PathBuf;
use std::str::FromStr;
use std::time::Duration;

use anyhow::anyhow;
use chrono::{Offset, Utc};
use chrono_tz::Tz;
use serde_json::{Map, Value};
use sqlx::mysql::MySqlConnectOptions;

pub struct Settings {
    pub database_url: String,
    pub tcp_port: u16,
    pub http_port: u16,
    pub logview_dir: PathBuf,
    pub logview_buffer_bytes: usize,
    pub flush_interval: Duration,
    pub report_keep_days: u32,
    pub late_hours: i64,
    pub timezone: Tz,
    pub web_dir: PathBuf,
    pub denied_permissions: HashSet<String>,
    pub defaults: RuntimeConfig,
    /// 为空表示单机。
    pub node_id: String,
    pub node_url: String,
    pub alert_interval: Duration,
    /// `(用户名, 密码)`。设置后写操作需要登录。
    pub admin: Option<(String, String)>,
    pub roles: Vec<String>,
    /// `(LDAP 地址, 用户 DN 模板, 默认角色级别)`。
    pub ldap: Option<(String, String, u32)>,
    pub smtp: Option<Smtp>,
}

pub const ROLES: [&str; 4] = ["consumer", "job", "alarm", "send"];

#[derive(Clone)]
pub struct Smtp {
    pub host: String,
    pub port: u16,
    pub tls: String,
    pub from: String,
    pub login: Option<(String, String)>,
}

impl Settings {
    pub fn from_env() -> anyhow::Result<Self> {
        Self::from_lookup(|name| std::env::var_os(name).map(|v| v.to_string_lossy().into_owned()))
    }

    pub fn from_lookup(get: impl Fn(&str) -> Option<String>) -> anyhow::Result<Self> {
        let logview_dir = match (get("CAT_LOGVIEW_DIR"), get("HOME")) {
            (Some(dir), _) => parse_path(&dir).map_err(|e| anyhow!("CAT_LOGVIEW_DIR 无效: {e}"))?,
            (None, Some(home)) => PathBuf::from(home).join("cat-data/logview-v2"),
            (None, None) => return Err(anyhow!("CAT_LOGVIEW_DIR 未设置，且没有 HOME 可用于默认值")),
        };
        // 错误信息不带原值，因为地址里有密码。
        let database_url = get("CAT_DATABASE_URL").unwrap_or_else(|| "mysql://cat:cat@127.0.0.1:3306/cat".into());
        parse_database_url(&database_url).map_err(|e| anyhow!("CAT_DATABASE_URL 无效: {e}"))?;
        let admin = match get("CAT_ADMIN_PASSWORD").filter(|p| !p.is_empty()) {
            Some(password) if password.chars().count() < 8 => return Err(anyhow!("CAT_ADMIN_PASSWORD 至少 8 个字符")),
            Some(password) => Some((get("CAT_ADMIN_USER").filter(|u| !u.is_empty()).unwrap_or_else(|| "admin".into()), password)),
            None => None,
        };
        let env = |name: &str| get(name).filter(|v| !v.trim().is_empty());
        let roles: Vec<String> = env("CAT_ROLES")
            .map_or_else(|| ROLES.map(String::from).to_vec(), |v| if v == "console" { Vec::new() } else { v.split(',').map(|r| r.trim().to_owned()).collect() });
        if let Some(bad) = roles.iter().find(|r| !ROLES.contains(&r.as_str())) {
            return Err(anyhow!("CAT_ROLES 的值 {bad:?} 无效，可选 consumer、job、alarm、send，或单独写 console"));
        }
        let ldap = match env("CAT_LDAP_URL") {
            Some(_) if admin.is_none() => return Err(anyhow!("使用 LDAP 前需设置 CAT_ADMIN_PASSWORD")),
            Some(url) if !url.starts_with("ldap://") && !url.starts_with("ldaps://") => return Err(anyhow!("CAT_LDAP_URL 需以 ldap:// 或 ldaps:// 开头")),
            Some(url) => {
                let template = env("CAT_LDAP_USER_DN_TPL").filter(|t| t.contains("{0}")).ok_or_else(|| anyhow!("CAT_LDAP_USER_DN_TPL 需包含 {{0}}"))?;
                Some((url, template, read(&get, "CAT_LDAP_ROLE", "1", parse)?))
            }
            None => None,
        };
        let smtp = match env("CAT_SMTP_HOST") {
            Some(host) => {
                let tls = read(&get, "CAT_SMTP_TLS", "starttls", |v| match v {
                    "starttls" | "tls" | "none" => Ok(v.to_owned()),
                    _ => Err("只能是 starttls、tls 或 none".into()),
                })?;
                let port = match tls.as_str() {
                    "tls" => "465",
                    "none" => "25",
                    _ => "587",
                };
                Some(Smtp {
                    host,
                    port: read(&get, "CAT_SMTP_PORT", port, parse::<NonZeroU16>)?.get(),
                    tls,
                    from: env("CAT_SMTP_FROM").ok_or_else(|| anyhow!("CAT_SMTP_FROM 未设置"))?,
                    login: env("CAT_SMTP_USER").map(|u| (u, env("CAT_SMTP_PASSWORD").unwrap_or_default())),
                })
            }
            None => None,
        };
        Ok(Self {
            roles,
            ldap,
            smtp,
            node_id: read(&get, "CAT_NODE_ID", "", parse_node_id)?,
            node_url: read(&get, "CAT_NODE_URL", "", parse_node_url)?,
            alert_interval: Duration::from_millis(read(&get, "CAT_ALERT_INTERVAL_MS", "60000", parse::<NonZeroU64>)?.get()),
            admin,
            database_url,
            tcp_port: read(&get, "CAT_TCP_PORT", "2280", parse::<NonZeroU16>)?.get(),
            http_port: read(&get, "CAT_HTTP_PORT", "8080", parse::<NonZeroU16>)?.get(),
            logview_dir,
            logview_buffer_bytes: read(&get, "CAT_LOGVIEW_BUFFER_MB", "64", parse::<NonZeroU32>)?.get() as usize * 1024 * 1024,
            flush_interval: Duration::from_millis(read(&get, "CAT_FLUSH_INTERVAL_MS", "30000", parse::<NonZeroU64>)?.get()),
            report_keep_days: read(&get, "CAT_REPORT_KEEP_DAYS", "90", parse)?,
            late_hours: read(&get, "CAT_LATE_HOURS", "24", parse::<u32>)?.into(),
            timezone: read(&get, "CAT_TIMEZONE", "Asia/Shanghai", parse_timezone)?,
            web_dir: read(&get, "CAT_WEB_DIR", "./web", parse_path)?,
            denied_permissions: get("CAT_DENIED_PERMISSIONS").unwrap_or_default().split(',').map(str::trim).filter(|p| !p.is_empty()).map(str::to_owned).collect(),
            defaults: RuntimeConfig {
                advertise_ip: read(&get, "CAT_ADVERTISE_IP", "127.0.0.1", parse_advertise_ip)?,
                sample: read(&get, "CAT_SAMPLE", "1.0", parse_sample)?,
                logview_keep_hours: read(&get, "CAT_LOGVIEW_KEEP_HOURS", "24", parse_logview_keep_hours)?,
                long_transaction_ms: read(&get, "CAT_LONG_TRANSACTION_MS", "1000", parse_long_transaction_ms)?,
            },
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RuntimeConfig {
    pub advertise_ip: Ipv4Addr,
    pub sample: f64,
    pub logview_keep_hours: i64,
    pub long_transaction_ms: u64,
}

impl RuntimeConfig {
    /// 缺少的字段保持原值，任何一项不合格就整体失败。
    pub fn merged(mut self, incoming: &Map<String, Value>) -> Result<Self, String> {
        if let Some(value) = incoming.get("advertiseIp") {
            self.advertise_ip =
                value.as_str().ok_or_else(|| "必须是字符串".to_owned()).and_then(parse_advertise_ip).map_err(|e| format!("advertiseIp {value} 无效: {e}"))?;
        }
        if let Some(value) = incoming.get("sample") {
            let text = value.as_str().map_or_else(|| value.to_string(), str::to_owned);
            self.sample = parse_sample(&text).map_err(|e| format!("sample {value} 无效: {e}"))?;
        }
        if let Some(value) = incoming.get("logviewKeepHours") {
            self.logview_keep_hours = parse_logview_keep_hours(&value.to_string()).map_err(|e| format!("logviewKeepHours {value} 无效: {e}"))?;
        }
        if let Some(value) = incoming.get("longTransactionMs") {
            self.long_transaction_ms = parse_long_transaction_ms(&value.to_string()).map_err(|e| format!("longTransactionMs {value} 无效: {e}"))?;
        }
        Ok(self)
    }

    /// 逐个字段校验，去掉不合法的并记警告，用于读取数据库里的旧配置。
    pub fn retain_valid(incoming: &mut Map<String, Value>) {
        let any = Self { advertise_ip: Ipv4Addr::LOCALHOST, sample: 1.0, logview_keep_hours: 24, long_transaction_ms: 1000 };
        incoming.retain(|field, value| {
            let checked = any.merged(&Map::from_iter([(field.clone(), value.clone())]));
            if let Err(error) = &checked {
                tracing::warn!("忽略数据库中不合法的运行配置: {error}");
            }
            checked.is_ok()
        });
    }
}

fn read<T>(get: impl Fn(&str) -> Option<String>, name: &str, default: &str, parse: impl Fn(&str) -> Result<T, String>) -> anyhow::Result<T> {
    let text = get(name).unwrap_or_else(|| default.to_owned());
    parse(&text).map_err(|e| anyhow!("{name} 的值 {text:?} 无效: {e}"))
}

fn parse<T: FromStr<Err: Display>>(text: &str) -> Result<T, String> {
    text.parse().map_err(|e: T::Err| e.to_string())
}

fn parse_path(text: &str) -> Result<PathBuf, String> {
    if text.is_empty() { Err("路径不能为空".into()) } else { Ok(text.into()) }
}

fn parse_database_url(text: &str) -> Result<MySqlConnectOptions, String> {
    if !text.starts_with("mysql://") {
        return Err("必须以 mysql:// 开头".into());
    }
    parse(text)
}

/// 报表按整点切分，所以只支持与 UTC 相差整小时的时区。
fn parse_timezone(text: &str) -> Result<Tz, String> {
    let tz: Tz = parse(text)?;
    if Utc::now().with_timezone(&tz).offset().fix().local_minus_utc() % 3600 == 0 { Ok(tz) } else { Err("只支持与 UTC 相差整小时的时区".into()) }
}

fn parse_node_id(text: &str) -> Result<String, String> {
    if text.len() <= 64 && text.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b)) {
        Ok(text.into())
    } else {
        Err("只能包含字母、数字和 - _ .，最多 64 个字符".into())
    }
}

fn parse_node_url(text: &str) -> Result<String, String> {
    if text.is_empty() || text.starts_with("http://") || text.starts_with("https://") {
        Ok(text.trim_end_matches('/').into())
    } else {
        Err("必须以 http:// 或 https:// 开头".into())
    }
}

fn parse_advertise_ip(text: &str) -> Result<Ipv4Addr, String> {
    text.trim().parse().map_err(|_| "必须是点分 IPv4 地址".into())
}

/// 下限不是 0：C 客户端把 `1 / 采样率` 转成整数再取模，1e-20 这样的值同样会除零崩溃。
pub fn parse_sample(text: &str) -> Result<f64, String> {
    text.parse().ok().filter(|v| (0.000001..=1.0).contains(v)).ok_or_else(|| "采样率必须在 0.000001 到 1 之间，0 或过小的值会让 Python 客户端崩溃".into())
}

fn parse_logview_keep_hours(text: &str) -> Result<i64, String> {
    text.parse().ok().filter(|v| (1..=720).contains(v)).ok_or_else(|| "必须是 1 到 720 的整数".into())
}

fn parse_long_transaction_ms(text: &str) -> Result<u64, String> {
    text.parse().ok().filter(|v| (1..=3_600_000).contains(v)).ok_or_else(|| "必须是 1 到 3600000 的整数".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn settings(vars: &[(&str, &str)]) -> anyhow::Result<Settings> {
        let vars = [&[("HOME", "/home/cat")], vars].concat();
        Settings::from_lookup(|name| vars.iter().rev().find(|(n, _)| *n == name).map(|(_, v)| (*v).to_owned()))
    }

    fn merge(incoming: Value) -> Result<RuntimeConfig, String> {
        settings(&[]).unwrap().defaults.merged(incoming.as_object().unwrap())
    }

    #[test]
    fn defaults() {
        let s = settings(&[]).unwrap();
        assert_eq!(s.database_url, "mysql://cat:cat@127.0.0.1:3306/cat");
        assert_eq!((s.tcp_port, s.http_port), (2280, 8080));
        assert_eq!(s.logview_dir, PathBuf::from("/home/cat/cat-data/logview-v2"));
        assert_eq!(s.logview_buffer_bytes, 64 * 1024 * 1024);
        assert_eq!(s.flush_interval, Duration::from_secs(30));
        assert_eq!((s.report_keep_days, s.late_hours), (90, 24));
        assert_eq!(s.timezone, chrono_tz::Asia::Shanghai);
        assert_eq!(s.web_dir, PathBuf::from("./web"));
        assert!(s.denied_permissions.is_empty());
        assert_eq!(s.defaults, RuntimeConfig { advertise_ip: Ipv4Addr::LOCALHOST, sample: 1.0, logview_keep_hours: 24, long_transaction_ms: 1000 });
    }

    #[test]
    fn reads_every_variable() {
        let s = settings(&[
            ("CAT_DATABASE_URL", "mysql://u:p@db:3307/x"),
            ("CAT_TCP_PORT", "12280"),
            ("CAT_HTTP_PORT", "18080"),
            ("CAT_ADVERTISE_IP", " 10.0.0.5 "),
            ("CAT_LOGVIEW_DIR", "/data/logview"),
            ("CAT_LOGVIEW_KEEP_HOURS", "48"),
            ("CAT_LOGVIEW_BUFFER_MB", "8"),
            ("CAT_SAMPLE", "0.5"),
            ("CAT_LONG_TRANSACTION_MS", "800"),
            ("CAT_FLUSH_INTERVAL_MS", "5000"),
            ("CAT_REPORT_KEEP_DAYS", "0"),
            ("CAT_LATE_HOURS", "2"),
            ("CAT_TIMEZONE", "UTC"),
            ("CAT_WEB_DIR", "/app/web"),
            ("CAT_DENIED_PERMISSIONS", "config:runtime:update, logview:message:query,"),
        ])
        .unwrap();
        assert_eq!(s.database_url, "mysql://u:p@db:3307/x");
        assert_eq!((s.tcp_port, s.http_port), (12280, 18080));
        assert_eq!(s.logview_dir, PathBuf::from("/data/logview"));
        assert_eq!(s.logview_buffer_bytes, 8 * 1024 * 1024);
        assert_eq!(s.flush_interval, Duration::from_secs(5));
        assert_eq!((s.report_keep_days, s.late_hours), (0, 2));
        assert_eq!(s.timezone, chrono_tz::UTC);
        assert_eq!(s.web_dir, PathBuf::from("/app/web"));
        assert_eq!(s.denied_permissions, HashSet::from(["config:runtime:update".to_owned(), "logview:message:query".to_owned()]));
        assert_eq!(s.defaults, RuntimeConfig { advertise_ip: Ipv4Addr::new(10, 0, 0, 5), sample: 0.5, logview_keep_hours: 48, long_transaction_ms: 800 });
    }

    #[test]
    fn invalid_values_name_the_variable() {
        for (name, value) in [
            ("CAT_DATABASE_URL", "postgres://cat:cat@127.0.0.1/cat"),
            ("CAT_TCP_PORT", "65536"),
            ("CAT_TCP_PORT", "0"),
            ("CAT_HTTP_PORT", "http"),
            ("CAT_ADVERTISE_IP", "cat.local"),
            ("CAT_ADVERTISE_IP", "::1"),
            ("CAT_LOGVIEW_DIR", ""),
            ("CAT_LOGVIEW_KEEP_HOURS", "721"),
            ("CAT_LOGVIEW_BUFFER_MB", "0"),
            ("CAT_SAMPLE", "0"),
            ("CAT_SAMPLE", "1e-20"),
            ("CAT_LONG_TRANSACTION_MS", "0"),
            ("CAT_FLUSH_INTERVAL_MS", "0"),
            ("CAT_REPORT_KEEP_DAYS", "-1"),
            ("CAT_LATE_HOURS", "-1"),
            ("CAT_TIMEZONE", "Asia/Kolkata"),
            ("CAT_TIMEZONE", "Mars/Base"),
            ("CAT_WEB_DIR", ""),
            ("CAT_NODE_ID", "a b"),
            ("CAT_NODE_URL", "10.0.0.1"),
            ("CAT_ALERT_INTERVAL_MS", "0"),
            ("CAT_ADMIN_PASSWORD", "short"),
        ] {
            let error = settings(&[(name, value)]).err().unwrap_or_else(|| panic!("{name}={value} accepted")).to_string();
            assert!(error.contains(name), "{error}");
        }
    }

    #[test]
    fn database_url_error_hides_password() {
        let error = settings(&[("CAT_DATABASE_URL", "mysql://cat:s3cret@127.0.0.1:port/cat")]).err().unwrap();
        assert!(!format!("{error:?}").contains("s3cret"), "{error:?}");
    }

    #[test]
    fn sample_must_be_in_range() {
        for bad in [json!(0), json!(1e-20), json!("1e-20"), json!(0.0000009), json!(-1), json!(1.1), json!("abc"), json!("NaN"), json!(""), json!(null), json!(true)] {
            assert!(merge(json!({ "sample": bad })).unwrap_err().contains("采样率必须在 0.000001 到 1 之间"), "{bad}");
        }
        assert_eq!(merge(json!({"sample": "0.5"})).unwrap().sample, 0.5);
        assert_eq!(merge(json!({"sample": 1})).unwrap().sample, 1.0);
        assert_eq!(merge(json!({"sample": 0.000001})).unwrap().sample, 0.000001);
    }

    #[test]
    fn merge_checks_every_field() {
        for bad in [
            json!({"advertiseIp": "cat.example.com;evil"}),
            json!({"advertiseIp": 1}),
            json!({"logviewKeepHours": 0}),
            json!({"logviewKeepHours": 721}),
            json!({"logviewKeepHours": 1.5}),
            json!({"logviewKeepHours": ""}),
            json!({"longTransactionMs": 0}),
            json!({"longTransactionMs": 3_600_001}),
            json!({"longTransactionMs": null}),
        ] {
            let field = bad.as_object().unwrap().keys().next().unwrap().clone();
            assert!(merge(bad).unwrap_err().contains(&field));
        }
    }

    #[test]
    fn merge_is_all_or_nothing() {
        let config = settings(&[]).unwrap().defaults;
        let full = json!({"advertiseIp": " 10.0.0.5 ", "sample": 0.5, "logviewKeepHours": 48, "longTransactionMs": 800, "tcpPort": 1, "httpPort": 2, "logviewDir": "/x"});
        let updated = RuntimeConfig { advertise_ip: Ipv4Addr::new(10, 0, 0, 5), sample: 0.5, logview_keep_hours: 48, long_transaction_ms: 800 };
        assert_eq!(config.merged(full.as_object().unwrap()), Ok(updated));
        assert_eq!(config.merged(&Map::new()), Ok(config));
        let mut partly_bad = full.as_object().unwrap().clone();
        partly_bad.insert("longTransactionMs".into(), json!(0));
        assert!(config.merged(&partly_bad).is_err());
        assert_eq!(config, settings(&[]).unwrap().defaults);
    }
}
