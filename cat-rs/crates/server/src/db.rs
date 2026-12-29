use std::time::Duration;

use anyhow::Context;
use chrono::{NaiveDateTime, TimeZone};
use chrono_tz::Tz;
use serde_json::{Map, Value, json};
use sqlx::MySqlPool;
use sqlx::mysql::MySqlPoolOptions;

use crate::config::RuntimeConfig;
use crate::time::{hour_of, period_datetime};

const SCHEMA: &str = include_str!("../schema.sql");
const PURGE_BATCH: u64 = 1000;

pub struct Database {
    pub pool: MySqlPool,
    tz: Tz,
    /// 集群节点标识。单机为空串，沿用 `ip=''` 的行；集群中每个节点只写自己的行。
    pub node: String,
}

impl Database {
    /// 不会真正连接，数据库不可用时也能成功。必须在 tokio 运行时内调用。
    pub fn connect_lazy(url: &str, tz: Tz) -> anyhow::Result<Self> {
        let pool = MySqlPoolOptions::new().max_connections(8).acquire_timeout(Duration::from_secs(3)).connect_lazy(url).context("CAT_DATABASE_URL 无效")?;
        Ok(Self { pool, tz, node: String::new() })
    }

    pub async fn ensure_schema(&self) -> anyhow::Result<()> {
        for statement in SCHEMA.split(';').map(str::trim).filter(|s| !s.is_empty()) {
            sqlx::query(statement).execute(&self.pool).await?;
        }
        let collation: String = sqlx::query_scalar(
            "SELECT COLLATION_NAME FROM information_schema.COLUMNS WHERE TABLE_SCHEMA = DATABASE() AND TABLE_NAME = 'hourly_report' AND COLUMN_NAME = 'domain'",
        )
        .fetch_one(&self.pool)
        .await?;
        if collation != "utf8mb4_bin" {
            tracing::info!("hourly_report.domain 的排序规则从 {collation} 改为 utf8mb4_bin");
            sqlx::query("ALTER TABLE `hourly_report` MODIFY `domain` varchar(128) CHARACTER SET utf8mb4 COLLATE utf8mb4_bin NOT NULL COMMENT '应用名，区分大小写'")
                .execute(&self.pool)
                .await?;
        }
        Ok(())
    }

    /// 返回 `(name, content)`。
    pub async fn load_reports(&self, domain: &str, hour: i64) -> anyhow::Result<Vec<(String, String)>> {
        let sql = "SELECT name, content FROM hourly_report WHERE domain=? AND ip=? AND period=? AND del_flag=0";
        Ok(sqlx::query_as(sql).bind(domain).bind(&self.node).bind(period_datetime(hour, self.tz)).fetch_all(&self.pool).await?)
    }

    pub async fn load_report(&self, name: &str, domain: &str, hour: i64) -> anyhow::Result<Option<String>> {
        let sql = "SELECT content FROM hourly_report WHERE name=? AND domain=? AND ip='' AND period=? AND del_flag=0";
        Ok(sqlx::query_scalar(sql).bind(name).bind(domain).bind(period_datetime(hour, self.tz)).fetch_optional(&self.pool).await?)
    }

    /// 全部成功或全部不写。
    pub async fn save_reports(&self, domain: &str, hour: i64, rows: &[(&'static str, String)]) -> anyhow::Result<()> {
        let sql = "INSERT INTO hourly_report(name,domain,ip,period,content) VALUES(?,?,?,?,?) AS new \
            ON DUPLICATE KEY UPDATE content=new.content, updated_time=CURRENT_TIMESTAMP, updated_by='sys'";
        let period = period_datetime(hour, self.tz);
        let mut transaction = self.pool.begin().await?;
        for (name, content) in rows {
            sqlx::query(sql).bind(name).bind(domain).bind(&self.node).bind(period).bind(content).execute(&mut *transaction).await?;
        }
        Ok(transaction.commit().await?)
    }

    pub async fn domains(&self, hour: i64) -> anyhow::Result<Vec<String>> {
        let sql = "SELECT DISTINCT domain FROM hourly_report WHERE period=? AND (ip='' OR ?<>'') AND name<>'state' AND del_flag=0";
        Ok(sqlx::query_scalar(sql).bind(period_datetime(hour, self.tz)).bind(&self.node).fetch_all(&self.pool).await?)
    }

    pub fn clustered(&self) -> bool {
        !self.node.is_empty()
    }

    /// `[from, to)` 内有数据的小时，从新到旧。单机只看自己的行。
    pub async fn hours_in(&self, name: &str, domain: &str, from: i64, to: i64) -> anyhow::Result<Vec<i64>> {
        let sql =
            "SELECT DISTINCT period FROM hourly_report WHERE name=? AND domain=? AND period>=? AND period<? AND (ip='' OR ?<>'') AND del_flag=0 ORDER BY period DESC";
        let rows: Vec<NaiveDateTime> =
            sqlx::query_scalar(sql).bind(name).bind(domain).bind(self.at(from)).bind(self.at(to)).bind(&self.node).fetch_all(&self.pool).await?;
        Ok(rows.into_iter().filter_map(|p| self.hour(p)).collect())
    }

    /// 这一小时所有节点的同名报表；`include_own` 为假时只取其他节点的。
    pub async fn load_parts(&self, name: &str, domain: &str, hour: i64, include_own: bool) -> anyhow::Result<Vec<String>> {
        let sql = "SELECT content FROM hourly_report WHERE name=? AND domain=? AND period=? AND (ip='' OR ?<>'') AND (? OR ip<>?) AND del_flag=0";
        let query = sqlx::query_scalar(sql).bind(name).bind(domain).bind(self.at(hour)).bind(&self.node).bind(include_own).bind(&self.node);
        Ok(query.fetch_all(&self.pool).await?)
    }

    /// 同 [`Self::load_parts`]，带上节点标识。
    pub async fn load_node_parts(&self, name: &str, domain: &str, hour: i64) -> anyhow::Result<Vec<(String, String)>> {
        let sql = "SELECT ip, content FROM hourly_report WHERE name=? AND domain=? AND period=? AND del_flag=0";
        Ok(sqlx::query_as(sql).bind(name).bind(domain).bind(self.at(hour)).fetch_all(&self.pool).await?)
    }

    pub async fn domains_in(&self, from: i64, to: i64) -> anyhow::Result<Vec<String>> {
        let sql = "SELECT DISTINCT domain FROM hourly_report WHERE period>=? AND period<? AND name='transaction' AND (ip='' OR ?<>'') AND del_flag=0 \
            UNION SELECT DISTINCT domain FROM history_report WHERE span='day' AND period>=? AND period<? AND name='transaction' AND del_flag=0";
        let (a, b) = (self.at(from), self.at(to));
        Ok(sqlx::query_scalar(sql).bind(a).bind(b).bind(&self.node).bind(a).bind(b).fetch_all(&self.pool).await?)
    }

    fn at(&self, hour: i64) -> NaiveDateTime {
        period_datetime(hour, self.tz)
    }

    fn hour(&self, local: NaiveDateTime) -> Option<i64> {
        Some(hour_of(self.tz.from_local_datetime(&local).earliest()?.timestamp_millis()))
    }

    pub async fn load_history(&self, name: &str, domain: &str, span: &str, start: i64) -> anyhow::Result<Option<String>> {
        let sql = "SELECT content FROM history_report WHERE name=? AND domain=? AND span=? AND period=? AND del_flag=0";
        Ok(sqlx::query_scalar(sql).bind(name).bind(domain).bind(span).bind(self.at(start)).fetch_optional(&self.pool).await?)
    }

    /// 某周期内 `(domain, name)` 的已生成历史报表。
    pub async fn history_keys(&self, span: &str, start: i64) -> anyhow::Result<Vec<(String, String)>> {
        Ok(sqlx::query_as("SELECT domain, name FROM history_report WHERE span=? AND period=? AND del_flag=0")
            .bind(span)
            .bind(self.at(start))
            .fetch_all(&self.pool)
            .await?)
    }

    pub async fn hourly_keys(&self, from: i64, to: i64) -> anyhow::Result<Vec<(String, String)>> {
        let sql =
            "SELECT DISTINCT domain, name FROM hourly_report WHERE period>=? AND period<? AND name NOT IN ('series','machineSeries') AND (ip='' OR ?<>'') AND del_flag=0";
        Ok(sqlx::query_as(sql).bind(self.at(from)).bind(self.at(to)).bind(&self.node).fetch_all(&self.pool).await?)
    }

    pub async fn save_history(&self, name: &str, domain: &str, span: &str, start: i64, content: &str) -> anyhow::Result<()> {
        let sql = "INSERT INTO history_report(name,domain,span,period,content) VALUES(?,?,?,?,?) AS new \
            ON DUPLICATE KEY UPDATE content=new.content, updated_time=CURRENT_TIMESTAMP, updated_by='sys'";
        sqlx::query(sql).bind(name).bind(domain).bind(span).bind(self.at(start)).bind(content).execute(&self.pool).await?;
        Ok(())
    }

    /// 报表容量：`(起点, 周期, 报表, 应用, 节点, 字节数)`，最大的 200 行。
    pub async fn capacity(&self, from: i64, to: i64, domain: &str) -> anyhow::Result<Vec<(NaiveDateTime, String, String, String, String, i64)>> {
        let sql = "SELECT period, 'hour' AS span, name, domain, ip, CAST(LENGTH(content) AS SIGNED) AS size FROM hourly_report WHERE period>=? AND period<? AND (?='' OR domain=?) AND del_flag=0 \
            UNION ALL SELECT period, span, name, domain, '', CAST(LENGTH(content) AS SIGNED) FROM history_report WHERE period>=? AND period<? AND (?='' OR domain=?) AND del_flag=0 \
            ORDER BY size DESC LIMIT 1000";
        let (a, b) = (self.at(from), self.at(to));
        let query = sqlx::query_as(sql).bind(a).bind(b).bind(domain).bind(domain).bind(a).bind(b).bind(domain).bind(domain);
        Ok(query.fetch_all(&self.pool).await?)
    }

    pub async fn load_config(&self, name: &str) -> anyhow::Result<Option<String>> {
        Ok(sqlx::query_scalar("SELECT content FROM cat_config WHERE name=? AND del_flag=0").bind(name).fetch_optional(&self.pool).await?)
    }

    pub async fn save_config(&self, name: &str, content: &str) -> anyhow::Result<()> {
        let sql = "INSERT INTO cat_config(name,content) VALUES(?,?) AS new ON DUPLICATE KEY UPDATE content=new.content, updated_time=CURRENT_TIMESTAMP, updated_by='sys'";
        sqlx::query(sql).bind(name).bind(content).execute(&self.pool).await?;
        Ok(())
    }

    /// 物理删除早于 `before_hour` 的行，返回删除行数。
    pub async fn purge_reports(&self, before_hour: i64) -> anyhow::Result<u64> {
        let before = period_datetime(before_hour, self.tz);
        let mut total = 0;
        loop {
            let deleted = sqlx::query("DELETE FROM hourly_report WHERE period < ? LIMIT ?").bind(before).bind(PURGE_BATCH).execute(&self.pool).await?.rows_affected();
            total += deleted;
            if deleted < PURGE_BATCH {
                return Ok(total);
            }
            tokio::task::yield_now().await;
        }
    }

    /// 历史报表和告警记录保留更久。
    pub async fn purge_archive(&self, before_hour: i64) -> anyhow::Result<()> {
        for sql in ["DELETE FROM history_report WHERE period < ? LIMIT 100", "DELETE FROM alert_record WHERE alert_time < ? LIMIT 1000"] {
            sqlx::query(sql).bind(self.at(before_hour)).execute(&self.pool).await?;
        }
        Ok(())
    }

    /// 没有保存过时返回 `None`。不合法的字段会被去掉，由调用者用默认值补上。
    pub async fn load_runtime(&self) -> anyhow::Result<Option<Map<String, Value>>> {
        let content: Option<String> = sqlx::query_scalar("SELECT content FROM cat_config WHERE name='runtime' AND del_flag=0").fetch_optional(&self.pool).await?;
        let Some(content) = content else { return Ok(None) };
        match serde_json::from_str::<Map<String, Value>>(&content) {
            Ok(mut fields) => {
                RuntimeConfig::retain_valid(&mut fields);
                Ok(Some(fields))
            }
            Err(error) => {
                tracing::warn!("忽略数据库中无法解析的运行配置: {error}");
                Ok(None)
            }
        }
    }

    pub async fn save_runtime(&self, config: &RuntimeConfig) -> anyhow::Result<()> {
        let content = json!({
            "advertiseIp": config.advertise_ip,
            "sample": config.sample,
            "logviewKeepHours": config.logview_keep_hours,
            "longTransactionMs": config.long_transaction_ms,
        });
        let sql = "INSERT INTO cat_config(name,content) VALUES('runtime',?) AS new \
            ON DUPLICATE KEY UPDATE content=new.content, updated_time=CURRENT_TIMESTAMP, updated_by='sys'";
        sqlx::query(sql).bind(content.to_string()).execute(&self.pool).await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;
    use std::sync::atomic::{AtomicU32, Ordering};

    use chrono::{DateTime, Utc};
    use chrono_tz::Asia::Shanghai;
    use sqlx::AssertSqlSafe;

    const HOUR: i64 = 499_490;

    /// 每个测试用自己的临时库，所以可以并行，也能断言整张表。没有 `CAT_TEST_DATABASE_URL` 时返回 `None`。
    async fn empty_database() -> Option<Database> {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let Ok(url) = std::env::var("CAT_TEST_DATABASE_URL") else {
            println!("跳过：没有设置 CAT_TEST_DATABASE_URL");
            return None;
        };
        let name = format!("cat_test_{}_{}_{}", std::process::id(), crate::time::now_ms(), NEXT.fetch_add(1, Ordering::Relaxed));
        let admin = MySqlPool::connect(&url).await.unwrap();
        sqlx::query(AssertSqlSafe(format!("CREATE DATABASE `{name}`"))).execute(&admin).await.unwrap();
        admin.close().await;
        let (server, _) = url.rsplit_once('/').unwrap();
        Some(Database::connect_lazy(&format!("{server}/{name}"), Shanghai).unwrap())
    }

    async fn database() -> Option<Database> {
        let db = empty_database().await?;
        db.ensure_schema().await.unwrap();
        Some(db)
    }

    async fn drop_database(db: Database) {
        let name: String = sqlx::query_scalar("SELECT DATABASE()").fetch_one(&db.pool).await.unwrap();
        sqlx::query(AssertSqlSafe(format!("DROP DATABASE `{name}`"))).execute(&db.pool).await.unwrap();
    }

    async fn count(db: &Database) -> i64 {
        sqlx::query_scalar("SELECT COUNT(*) FROM hourly_report").fetch_one(&db.pool).await.unwrap()
    }

    fn rows(content: &str) -> Vec<(&'static str, String)> {
        vec![("transaction", content.to_owned())]
    }

    #[tokio::test]
    async fn schema_can_be_applied_repeatedly() {
        let Some(db) = database().await else { return };
        db.ensure_schema().await.unwrap();
        drop_database(db).await;
    }

    #[tokio::test]
    async fn old_table_becomes_case_sensitive_and_keeps_its_rows() {
        let Some(db) = empty_database().await else { return };
        let old = SCHEMA.replace("CHARACTER SET utf8mb4 COLLATE utf8mb4_bin ", "");
        assert_ne!(old, SCHEMA);
        for statement in old.split(';').map(str::trim).filter(|s| !s.is_empty()) {
            sqlx::query(AssertSqlSafe(statement)).execute(&db.pool).await.unwrap();
        }
        let collation =
            "SELECT COLLATION_NAME FROM information_schema.COLUMNS WHERE TABLE_SCHEMA = DATABASE() AND TABLE_NAME = 'hourly_report' AND COLUMN_NAME = 'domain'";
        assert_eq!(sqlx::query_scalar::<_, String>(collation).fetch_one(&db.pool).await.unwrap(), "utf8mb4_0900_ai_ci");
        db.save_reports("Shop", HOUR, &rows("old")).await.unwrap();
        db.ensure_schema().await.unwrap();
        assert_eq!(sqlx::query_scalar::<_, String>(collation).fetch_one(&db.pool).await.unwrap(), "utf8mb4_bin");
        assert_eq!(db.load_report("transaction", "Shop", HOUR).await.unwrap().as_deref(), Some("old"));
        assert_eq!(db.load_report("transaction", "shop", HOUR).await.unwrap(), None);
        drop_database(db).await;
    }

    /// Java 版可能已经把 `domain` 改成 `utf8mb4_bin`。`ALTER` 会改掉列注释，所以建表语句不变就说明没有再改表。
    #[tokio::test]
    async fn already_upgraded_table_is_left_alone() {
        let Some(db) = empty_database().await else { return };
        let upgraded = SCHEMA.replace("应用名，区分大小写", "应用名");
        for statement in upgraded.split(';').map(str::trim).filter(|s| !s.is_empty()) {
            sqlx::query(AssertSqlSafe(statement)).execute(&db.pool).await.unwrap();
        }
        db.save_reports("Shop", HOUR, &rows("java")).await.unwrap();
        let definition = || async { sqlx::query_as::<_, (String, String)>("SHOW CREATE TABLE hourly_report").fetch_one(&db.pool).await.unwrap().1 };
        let before = definition().await;
        assert!(before.contains("COMMENT '应用名'"));
        db.ensure_schema().await.unwrap();
        assert_eq!(definition().await, before);
        assert_eq!(db.load_report("transaction", "Shop", HOUR).await.unwrap().as_deref(), Some("java"));
        drop_database(db).await;
    }

    #[tokio::test]
    async fn saving_again_replaces_the_row() {
        let Some(db) = database().await else { return };
        let updated_time = "SELECT updated_time FROM hourly_report";
        db.save_reports("app", HOUR, &rows("first")).await.unwrap();
        let before: DateTime<Utc> = sqlx::query_scalar(updated_time).fetch_one(&db.pool).await.unwrap();
        tokio::time::sleep(Duration::from_millis(1100)).await;
        db.save_reports("app", HOUR, &rows("第二次 😀")).await.unwrap();
        let after: DateTime<Utc> = sqlx::query_scalar(updated_time).fetch_one(&db.pool).await.unwrap();
        assert!(after > before);
        assert_eq!(count(&db).await, 1);
        assert_eq!(db.load_reports("app", HOUR).await.unwrap(), [("transaction".to_owned(), "第二次 😀".to_owned())]);
        let period: String = sqlx::query_scalar("SELECT CAST(period AS CHAR) FROM hourly_report").fetch_one(&db.pool).await.unwrap();
        assert_eq!(period, "2026-12-25 10:00:00");
        drop_database(db).await;
    }

    #[tokio::test]
    async fn domains_are_case_sensitive() {
        let Some(db) = database().await else { return };
        db.save_reports("Shop", HOUR, &rows("upper")).await.unwrap();
        db.save_reports("shop", HOUR, &rows("lower")).await.unwrap();
        db.save_reports("later", HOUR + 1, &rows("later")).await.unwrap();
        assert_eq!(db.load_report("transaction", "Shop", HOUR).await.unwrap().as_deref(), Some("upper"));
        let mut domains = db.domains(HOUR).await.unwrap();
        domains.sort();
        assert_eq!(domains, ["Shop", "shop"]);
        drop_database(db).await;
    }

    #[tokio::test]
    async fn failed_save_writes_nothing_and_does_not_affect_others() {
        let Some(db) = database().await else { return };
        assert!(db.save_reports(&"a".repeat(129), HOUR, &rows("x")).await.is_err());
        let second_row_too_long = [("transaction", "x".to_owned()), ("a-report-name-longer-than-32-characters", "x".to_owned())];
        assert!(db.save_reports("app", HOUR, &second_row_too_long).await.is_err());
        assert_eq!(count(&db).await, 0);
        db.save_reports(&"名".repeat(128), HOUR, &rows("x")).await.unwrap();
        assert_eq!(count(&db).await, 1);
        drop_database(db).await;
    }

    #[tokio::test]
    async fn purge_deletes_only_older_rows() {
        let Some(db) = database().await else { return };
        let mut old = db.pool.begin().await.unwrap();
        for i in 0..PURGE_BATCH + 5 {
            let sql = "INSERT INTO hourly_report(name,domain,period,content) VALUES('event',?,?,'{}')";
            sqlx::query(sql).bind(format!("app-{i}")).bind(period_datetime(HOUR - 1, Shanghai)).execute(&mut *old).await.unwrap();
        }
        old.commit().await.unwrap();
        db.save_reports("app", HOUR, &rows("keep")).await.unwrap();
        assert_eq!(db.purge_reports(HOUR).await.unwrap(), PURGE_BATCH + 5);
        assert_eq!(db.purge_reports(HOUR).await.unwrap(), 0);
        assert_eq!(db.domains(HOUR).await.unwrap(), ["app"]);
        drop_database(db).await;
    }

    #[tokio::test]
    async fn runtime_config_round_trips() {
        let Some(db) = database().await else { return };
        let defaults = RuntimeConfig { advertise_ip: Ipv4Addr::LOCALHOST, sample: 1.0, logview_keep_hours: 24, long_transaction_ms: 1000 };
        assert_eq!(db.load_runtime().await.unwrap(), None);
        for config in [defaults, RuntimeConfig { advertise_ip: Ipv4Addr::new(10, 0, 0, 5), sample: 0.000001, logview_keep_hours: 48, long_transaction_ms: 800 }] {
            db.save_runtime(&config).await.unwrap();
            let loaded = db.load_runtime().await.unwrap().unwrap();
            assert_eq!(loaded.len(), 4);
            assert_eq!(defaults.merged(&loaded), Ok(config));
        }
        drop_database(db).await;
    }

    #[tokio::test]
    async fn invalid_stored_config_is_ignored() {
        let Some(db) = database().await else { return };
        for (content, expected) in [
            (r#"{"sample":0}"#, Some(json!({}))),
            (r#"{"sample":0,"advertiseIp":"cat.local","logviewKeepHours":48}"#, Some(json!({"logviewKeepHours": 48}))),
            ("not json", None),
        ] {
            sqlx::query("REPLACE INTO cat_config(name,content) VALUES('runtime',?)").bind(content).execute(&db.pool).await.unwrap();
            assert_eq!(db.load_runtime().await.unwrap().map(Value::Object), expected);
        }
        drop_database(db).await;
    }
}
