use std::net::SocketAddr;
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, PoisonError, RwLock};
use std::time::Duration;

use anyhow::Context;
use tokio::net::TcpListener;
use tokio::sync::{OnceCell, oneshot};
use tokio::time::{sleep, timeout};
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

use crate::config::{RuntimeConfig, Settings};
use crate::db::Database;
use crate::ingest;
use crate::logview::{LogviewQueue, run_writer};
use crate::report::service::{FlushStats, ReportService};
use crate::time::{hour_of, now_ms};

const DATABASE_WAIT: Duration = Duration::from_secs(5);
const LOGVIEW_STOP: Duration = Duration::from_secs(2);
const FINAL_FLUSH: Duration = Duration::from_secs(3);

#[derive(Default)]
pub struct Counters {
    pub received: AtomicU64,
    pub lost_decode: AtomicU64,
    pub lost_time: AtomicU64,
}

#[derive(Clone)]
pub struct AppState {
    pub settings: Arc<Settings>,
    pub runtime: Arc<RwLock<RuntimeConfig>>,
    pub db: Arc<Database>,
    pub reports: Arc<ReportService>,
    pub logview: LogviewQueue,
    pub counters: Arc<Counters>,
    database_ready: Arc<OnceCell<()>>,
}

impl AppState {
    pub fn runtime(&self) -> RuntimeConfig {
        *self.runtime.read().unwrap_or_else(PoisonError::into_inner)
    }

    /// 建表并加载运行配置，成功一次后不再执行。
    async fn prepare_database(&self) -> anyhow::Result<()> {
        let prepare = async {
            self.db.ensure_schema().await?;
            if let Some(stored) = self.db.load_runtime().await? {
                let merged = self.runtime().merged(&stored).map_err(anyhow::Error::msg)?;
                *self.runtime.write().unwrap_or_else(PoisonError::into_inner) = merged;
            }
            tracing::info!(runtime = ?self.runtime(), "数据库已就绪");
            anyhow::Ok(())
        };
        self.database_ready.get_or_try_init(|| prepare).await.copied()
    }

    /// 建表完成前不写库：旧表的 `domain` 不区分大小写，会把两个应用写进同一行。
    async fn flush(&self) -> anyhow::Result<FlushStats> {
        self.prepare_database().await.context("数据库不可用")?;
        let stats = self.reports.flush().await;
        tracing::debug!(written = stats.written, failed = stats.failed, "报表已刷盘");
        Ok(stats)
    }
}

/// 已绑定端口、还没开始收数据的服务。和 `run` 分开，测试才能拿到自动分配的端口和内部状态。
pub struct Server {
    pub app: AppState,
    pub tcp_addr: SocketAddr,
    tcp: TcpListener,
    logview_done: oneshot::Receiver<()>,
}

impl Server {
    pub async fn start(settings: Settings) -> anyhow::Result<Self> {
        let db = Arc::new(Database::connect_lazy(&settings.database_url, settings.timezone)?);
        let (logview, commands) = LogviewQueue::new(settings.logview_buffer_bytes);
        let app = AppState {
            runtime: Arc::new(RwLock::new(settings.defaults)),
            reports: Arc::new(ReportService::new(db.clone(), settings.timezone)),
            settings: Arc::new(settings),
            db,
            logview,
            counters: Arc::default(),
            database_ready: Arc::default(),
        };
        let connect = async {
            while let Err(error) = app.prepare_database().await {
                tracing::warn!("数据库还不可用: {error:#}");
                sleep(Duration::from_millis(500)).await;
            }
        };
        if timeout(DATABASE_WAIT, connect).await.is_err() {
            tracing::error!("数据库在 {} 秒内没有就绪，先用环境变量里的配置启动，在后台重试", DATABASE_WAIT.as_secs());
        }
        let tcp = ingest::listen(app.settings.tcp_port).with_context(|| format!("无法监听 TCP 端口 {}", app.settings.tcp_port))?;
        let tcp_addr = tcp.local_addr()?;

        let (done, logview_done) = oneshot::channel();
        let (dir, config) = (app.settings.logview_dir.clone(), app.runtime.clone());
        std::thread::Builder::new().name("logview-writer".into()).spawn(move || {
            run_writer(commands, dir, || hour_of(now_ms()), || config.read().unwrap_or_else(PoisonError::into_inner).logview_keep_hours);
            let _ = done.send(());
        })?;
        Ok(Self { app, tcp_addr, tcp, logview_done })
    }

    /// 取消 `shutdown` 后最多约 7 秒返回，因为 Docker 默认 10 秒后强杀。
    pub async fn run(self, shutdown: CancellationToken) -> anyhow::Result<()> {
        let Self { app, tcp_addr, tcp, logview_done } = self;
        tracing::info!(%tcp_addr, "CAT 已启动");
        let connections = TaskTracker::new();
        let background = TaskTracker::new();
        background.spawn(ingest::serve_tcp(tcp, app.clone(), shutdown.clone(), connections.clone()));
        background.spawn(shutdown.clone().run_until_cancelled_owned(flush_forever(app.clone())));
        background.spawn(shutdown.clone().run_until_cancelled_owned(purge_forever(app.clone())));
        background.close();

        shutdown.cancelled().await;
        tracing::info!("开始停机");
        // 先等监听任务结束，之后不会再有新连接；刷盘任务也已停止，保证最后一次刷盘是唯一的调用者。
        background.wait().await;
        connections.close();
        connections.wait().await;
        app.logview.stop();
        if timeout(LOGVIEW_STOP, logview_done).await.is_err() {
            tracing::error!("Logview 没有在 {} 秒内写完", LOGVIEW_STOP.as_secs());
        }
        match timeout(FINAL_FLUSH, app.flush()).await {
            Ok(Ok(FlushStats { failed: 0, .. })) => tracing::info!("停机完成"),
            Ok(Ok(stats)) => tracing::error!("停机时有 {} 个应用小时写库失败，未写入的报表会丢失", stats.failed),
            Ok(Err(error)) => tracing::error!("停机时刷盘失败，未写入的报表会丢失: {error:#}"),
            Err(_) => tracing::error!("停机时刷盘超过 {} 秒，未写入的报表会丢失", FINAL_FLUSH.as_secs()),
        }
        Ok(())
    }
}

pub async fn run(settings: Settings, shutdown: CancellationToken) -> anyhow::Result<()> {
    Server::start(settings).await?.run(shutdown).await
}

async fn flush_forever(app: AppState) {
    while let Err(error) = app.prepare_database().await {
        tracing::warn!("数据库还不可用: {error:#}");
        sleep(DATABASE_WAIT).await;
    }
    loop {
        sleep(app.settings.flush_interval).await;
        if let Err(error) = app.flush().await {
            tracing::error!("刷盘失败: {error:#}");
        }
        app.reports.evict(hour_of(now_ms()));
    }
}

async fn purge_forever(app: AppState) {
    let keep_hours = i64::from(app.settings.report_keep_days) * 24;
    if keep_hours == 0 {
        return;
    }
    sleep(Duration::from_secs(60)).await;
    loop {
        match app.db.purge_reports((hour_of(now_ms()) - keep_hours).max(0)).await {
            Ok(deleted) => tracing::info!(deleted, "已清理过期的小时报表"),
            Err(error) => tracing::error!("清理过期的小时报表失败: {error:#}"),
        }
        sleep(Duration::from_secs(3600)).await;
    }
}
