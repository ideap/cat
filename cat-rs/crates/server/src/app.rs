use std::io;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, PoisonError, RwLock, mpsc};
use std::time::Duration;

use anyhow::Context;
use axum::Router;
use socket2::{Domain, Protocol, Socket, Type};
use tokio::net::TcpListener;
use tokio::sync::{Mutex, OnceCell, oneshot};
use tokio::time::{sleep, timeout};
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

use crate::alert::AlertConfig;
use crate::cluster::{Cluster, NodeStats};
use crate::config::{RuntimeConfig, Settings};
use crate::db::Database;
use crate::logview::{Command, LogviewQueue, run_writer};
use crate::ops::Ops;
use crate::report::service::{FlushStats, ReportService};
use crate::time::{hour_of, now_ms};
use crate::{http, ingest};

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
    /// 串行化运行配置的“写库、再改内存”，否则内存和数据库可能不一致。
    config_lock: Arc<Mutex<()>>,
    pub cluster: Arc<Cluster>,
    pub stats: Arc<std::sync::Mutex<NodeStats>>,
    ops: Arc<RwLock<Arc<Ops>>>,
    alerts: Arc<RwLock<Arc<AlertConfig>>>,
    ports: Arc<std::sync::OnceLock<(u16, u16)>>,
}

impl AppState {
    /// 不连接数据库。返回的接收端交给 Logview 写线程。必须在 tokio 运行时内调用。
    pub fn new(settings: Settings) -> anyhow::Result<(Self, mpsc::Receiver<Command>)> {
        let mut db = Database::connect_lazy(&settings.database_url, settings.timezone)?;
        db.node.clone_from(&settings.node_id);
        let db = Arc::new(db);
        let (logview, commands) = LogviewQueue::new(settings.logview_buffer_bytes);
        let app = Self {
            runtime: Arc::new(RwLock::new(settings.defaults)),
            reports: Arc::new(ReportService::new(db.clone(), settings.timezone)),
            settings: Arc::new(settings),
            db,
            logview,
            counters: Arc::default(),
            database_ready: Arc::default(),
            config_lock: Arc::default(),
            cluster: Arc::new(Cluster::new()?),
            stats: Arc::new(std::sync::Mutex::new(NodeStats { started_ms: now_ms(), ..Default::default() })),
            ops: Arc::default(),
            alerts: Arc::default(),
            ports: Arc::default(),
        };
        Ok((app, commands))
    }

    pub fn runtime(&self) -> RuntimeConfig {
        *self.runtime.read().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn ports(&self) -> (u16, u16) {
        *self.ports.get().unwrap_or(&(self.settings.tcp_port, self.settings.http_port))
    }

    pub fn with_stats<T>(&self, f: impl FnOnce(&mut NodeStats) -> T) -> T {
        f(&mut self.stats.lock().unwrap_or_else(PoisonError::into_inner))
    }

    pub fn node_stats(&self) -> NodeStats {
        use std::sync::atomic::Ordering::Relaxed;
        let mut stats = self.with_stats(|s| s.clone());
        (stats.received, stats.lost_decode, stats.lost_time) =
            (self.counters.received.load(Relaxed), self.counters.lost_decode.load(Relaxed), self.counters.lost_time.load(Relaxed));
        stats.logview_dropped = self.logview.dropped();
        stats
    }

    pub fn ops(&self) -> Arc<Ops> {
        self.ops.read().unwrap_or_else(PoisonError::into_inner).clone()
    }

    pub fn alerts(&self) -> Arc<AlertConfig> {
        self.alerts.read().unwrap_or_else(PoisonError::into_inner).clone()
    }

    pub async fn save_ops(&self, ops: Ops) -> anyhow::Result<()> {
        self.prepare_database().await?;
        let _guard = self.config_lock.lock().await;
        self.db.save_config("ops", &serde_json::to_string(&ops)?).await?;
        *self.ops.write().unwrap_or_else(PoisonError::into_inner) = Arc::new(ops);
        Ok(())
    }

    pub async fn save_alerts(&self, alerts: AlertConfig) -> anyhow::Result<()> {
        self.prepare_database().await?;
        let _guard = self.config_lock.lock().await;
        self.db.save_config("alerts", &serde_json::to_string(&alerts)?).await?;
        *self.alerts.write().unwrap_or_else(PoisonError::into_inner) = Arc::new(alerts);
        Ok(())
    }

    async fn load_shared<T: serde::de::DeserializeOwned>(&self, name: &str, slot: &RwLock<Arc<T>>) -> anyhow::Result<()> {
        if let Some(text) = self.db.load_config(name).await? {
            match serde_json::from_str(&text) {
                Ok(value) => *slot.write().unwrap_or_else(PoisonError::into_inner) = Arc::new(value),
                Err(error) => tracing::warn!("忽略数据库中无法解析的配置 {name}: {error}"),
            }
        }
        Ok(())
    }

    /// 读取其他节点写入的配置。
    pub async fn reload_settings(&self) -> anyhow::Result<()> {
        self.prepare_database().await?;
        let _guard = self.config_lock.lock().await;
        if let Some(stored) = self.db.load_runtime().await? {
            self.set_runtime(self.runtime().merged(&stored).map_err(anyhow::Error::msg)?);
        }
        self.load_shared("ops", &self.ops).await?;
        self.load_shared("alerts", &self.alerts).await
    }

    fn set_runtime(&self, mut config: RuntimeConfig) {
        if self.db.clustered() {
            // 库里的地址是各节点共用的，集群中每个节点保留自己的。
            config.advertise_ip = self.settings.defaults.advertise_ip;
        }
        *self.runtime.write().unwrap_or_else(PoisonError::into_inner) = config;
    }

    /// 先写库，成功后才在内存生效。`change` 拿到的是已经加载过数据库的当前值，否则会用环境变量的默认值覆盖库里的其他字段。
    pub async fn update_runtime<E>(&self, change: impl FnOnce(RuntimeConfig) -> Result<RuntimeConfig, E>) -> anyhow::Result<Result<RuntimeConfig, E>> {
        self.prepare_database().await?;
        let _guard = self.config_lock.lock().await;
        let config = match change(self.runtime()) {
            Ok(config) => config,
            Err(invalid) => return Ok(Err(invalid)),
        };
        self.db.save_runtime(&config).await?;
        self.set_runtime(config);
        Ok(Ok(config))
    }

    /// 建表并加载运行配置，成功一次后不再执行。
    async fn prepare_database(&self) -> anyhow::Result<()> {
        let prepare = async {
            self.db.ensure_schema().await?;
            if let Some(stored) = self.db.load_runtime().await? {
                self.set_runtime(self.runtime().merged(&stored).map_err(anyhow::Error::msg)?);
            }
            self.load_shared("ops", &self.ops).await?;
            self.load_shared("alerts", &self.alerts).await?;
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
    pub http_addr: SocketAddr,
    tcp: TcpListener,
    http: TcpListener,
    router: Router,
    logview_done: oneshot::Receiver<()>,
}

impl Server {
    pub async fn start(settings: Settings) -> anyhow::Result<Self> {
        let (app, commands) = AppState::new(settings)?;
        let router = http::router(app.clone())?;
        let connect = async {
            while let Err(error) = app.prepare_database().await {
                tracing::warn!("数据库还不可用: {error:#}");
                sleep(Duration::from_millis(500)).await;
            }
        };
        if timeout(DATABASE_WAIT, connect).await.is_err() {
            tracing::error!("数据库在 {} 秒内没有就绪，先用环境变量里的配置启动，在后台重试", DATABASE_WAIT.as_secs());
        }
        let tcp = listen(app.settings.tcp_port).with_context(|| format!("无法监听 TCP 端口 {}", app.settings.tcp_port))?;
        let http = listen(app.settings.http_port).with_context(|| format!("无法监听 HTTP 端口 {}", app.settings.http_port))?;
        let (tcp_addr, http_addr) = (tcp.local_addr()?, http.local_addr()?);
        let _ = app.ports.set((tcp_addr.port(), http_addr.port()));

        let (done, logview_done) = oneshot::channel();
        let (dir, config) = (app.settings.logview_dir.clone(), app.runtime.clone());
        std::thread::Builder::new().name("logview-writer".into()).spawn(move || {
            run_writer(commands, dir, || hour_of(now_ms()), || config.read().unwrap_or_else(PoisonError::into_inner).logview_keep_hours);
            let _ = done.send(());
        })?;
        Ok(Self { app, tcp_addr, http_addr, tcp, http, router, logview_done })
    }

    /// 取消 `shutdown` 后最多约 7.5 秒返回，因为 Docker 默认 10 秒后强杀。
    pub async fn run(self, shutdown: CancellationToken) -> anyhow::Result<()> {
        let Self { app, tcp_addr, http_addr, tcp, http, router, logview_done } = self;
        tracing::info!(%tcp_addr, %http_addr, "CAT 已启动");
        let stop_http = CancellationToken::new();
        let http = tokio::spawn(http::serve(http, router, stop_http.clone()));
        let connections = TaskTracker::new();
        let background = TaskTracker::new();
        background.spawn(ingest::serve_tcp(tcp, app.clone(), shutdown.clone(), connections.clone()));
        background.spawn(shutdown.clone().run_until_cancelled_owned(flush_forever(app.clone())));
        background.spawn(shutdown.clone().run_until_cancelled_owned(purge_forever(app.clone())));
        background.spawn(shutdown.clone().run_until_cancelled_owned(crate::cluster::run_forever(app.clone())));
        background.spawn(shutdown.clone().run_until_cancelled_owned(crate::alert::run_forever(app.clone())));
        background.spawn(shutdown.clone().run_until_cancelled_owned(history_forever(app.clone())));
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
        let _ = timeout(Duration::from_millis(500), crate::cluster::leave(&app)).await;
        stop_http.cancel();
        http.await?;
        Ok(())
    }
}

fn listen(port: u16) -> io::Result<TcpListener> {
    let socket = Socket::new(Domain::IPV4, Type::STREAM, Some(Protocol::TCP))?;
    socket.set_reuse_address(true)?;
    socket.set_nonblocking(true)?;
    socket.bind(&SocketAddr::from((Ipv4Addr::UNSPECIFIED, port)).into())?;
    socket.listen(1024)?;
    TcpListener::from_std(socket.into())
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

async fn history_forever(app: AppState) {
    sleep(Duration::from_secs(30)).await;
    loop {
        if crate::cluster::is_leader(&app) {
            match app.reports.run_history_job(app.settings.late_hours).await {
                Ok(built) => tracing::info!(built, "历史报表合并完成"),
                Err(error) => tracing::warn!("历史报表合并失败: {error:#}"),
            }
        }
        sleep(Duration::from_secs(1800)).await;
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
        let archive = (keep_hours * 4).max(400 * 24);
        if let Err(error) = app.db.purge_archive((hour_of(now_ms()) - archive).max(0)).await {
            tracing::error!("清理过期的历史报表失败: {error:#}");
        }
        sleep(Duration::from_secs(3600)).await;
    }
}
