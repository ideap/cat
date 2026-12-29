mod admin;
mod analysis;
mod client_router;
mod config;
mod detail;
mod health;
mod logview;
mod permission;
mod report;
pub mod response;

use std::path::Path;
use std::time::Duration;

use anyhow::ensure;
use axum::Router;
use axum::body::Body;
use axum::extract::{DefaultBodyLimit, Request, State};
use axum::http::header::{CACHE_CONTROL, HeaderValue, X_CONTENT_TYPE_OPTIONS, X_FRAME_OPTIONS};
use axum::http::{Method, StatusCode, Uri};
use axum::middleware::{self, Next};
use axum::response::Response;
use axum::routing::{MethodRouter, get, get_service, post, put};
use hyper_util::rt::{TokioIo, TokioTimer};
use tokio::net::TcpListener;
use tokio::time::{sleep, timeout};
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;
use tower::ServiceExt;
use tower_http::services::ServeDir;

use self::permission::guarded;
use self::response::ApiError;
use crate::app::AppState;
use crate::report::model::ReportKind;

const MAX_CONFIG_BYTES: usize = 64 * 1024;
const MAX_UPLOAD_BYTES: usize = 1024 * 1024;
const DRAIN: Duration = Duration::from_millis(500);
/// 控制台的前端路由，都返回 `index.html`。
const PAGES: [&str; 24] = [
    "/transaction",
    "/event",
    "/problem",
    "/heartbeat",
    "/logview",
    "/config",
    "/dashboard",
    "/cross",
    "/business",
    "/metric",
    "/state",
    "/dependency",
    "/topology",
    "/matrix",
    "/storage",
    "/cache",
    "/statistics",
    "/overload",
    "/cluster",
    "/trace",
    "/alert",
    "/alert-rules",
    "/policies",
    "/access",
];

pub struct Route {
    pub method: Method,
    pub path: &'static str,
    pub permission: &'static str,
    handler: MethodRouter<AppState>,
}

/// 全部接口。只有这里能注册接口，所以每个接口都有权限码。
pub fn routes() -> Vec<Route> {
    let query = |path, permission, handler| Route { method: Method::GET, path, permission, handler };
    let report = |kind| get(move |State(app): State<AppState>, query| report::report(kind, app, query));
    let write = |path, permission, handler: MethodRouter<AppState>| Route {
        method: Method::PUT,
        path,
        permission,
        handler: handler.layer(DefaultBodyLimit::max(MAX_UPLOAD_BYTES)),
    };
    let send = |path, permission, handler: MethodRouter<AppState>| Route {
        method: Method::POST,
        path,
        permission,
        handler: handler.layer(DefaultBodyLimit::max(MAX_UPLOAD_BYTES)),
    };
    vec![
        query("/api/overview", "report:overview:query", get(report::overview)),
        query("/api/reports/transaction", "report:transaction:query", report(ReportKind::Transaction)),
        query("/api/reports/event", "report:event:query", report(ReportKind::Event)),
        query("/api/reports/problem", "report:problem:query", report(ReportKind::Problem)),
        query("/api/reports/heartbeat", "report:heartbeat:query", report(ReportKind::Heartbeat)),
        query("/api/reports/business", "report:business:query", report(ReportKind::Business)),
        query("/api/reports/cross", "report:cross:query", report(ReportKind::Cross)),
        query("/api/reports/dependency", "report:dependency:query", report(ReportKind::Dependency)),
        query("/api/reports/matrix", "report:matrix:query", report(ReportKind::Matrix)),
        query("/api/reports/storage", "report:storage:query", report(ReportKind::Storage)),
        query("/api/reports/series", "report:trend:query", report(ReportKind::Series)),
        query("/api/trend", "report:trend:query", get(report::trend)),
        query("/api/detail", "report:detail:query", get(detail::detail)),
        query("/api/problems", "report:problem:query", get(detail::problems)),
        query("/api/business", "report:business:query", get(detail::business)),
        query("/api/state/history", "report:state:query", get(detail::state_history)),
        query("/api/health", "report:top:query", get(detail::health)),
        query("/api/alerts/summary", "alert:record:query", get(detail::alert_summary)),
        send("/api/alerts", "alert:record:update", post(admin::insert_alert)),
        send("/api/alerts/send", "alert:record:update", post(admin::send_alert)),
        query("/api/access", "auth:access:query", get(admin::access)),
        write("/api/access", "auth:access:update", put(admin::save_access)),
        query("/api/system", "system:ops:query", get(admin::system)),
        send("/api/system/checkpoint", "system:ops:update", post(admin::checkpoint)),
        query("/api/cluster/live", "cluster:peer:query", get(admin::live)),
        send("/api/cluster/send", "cluster:peer:create", post(admin::peer_send)),
        query("/api/top", "report:top:query", get(analysis::top)),
        query("/api/topology", "report:topology:query", get(analysis::topology)),
        query("/api/dependency", "report:dependency:query", get(analysis::dependency)),
        query("/api/storage", "report:storage:query", get(analysis::storage)),
        query("/api/cache", "report:cache:query", get(analysis::cache)),
        query("/api/statistics", "report:statistics:query", get(analysis::statistics)),
        query("/api/overload", "report:overload:query", get(analysis::overload)),
        query("/api/state", "report:state:query", get(admin::state)),
        query("/api/alerts", "alert:record:query", get(admin::alerts)),
        query("/api/alerts/config", "alert:rule:query", get(admin::alert_config)),
        write("/api/alerts/config", "alert:rule:update", put(admin::save_alert_config)),
        send("/api/alerts/test", "alert:rule:update", post(admin::test_channel)),
        query("/api/ops", "config:ops:query", get(admin::ops)),
        write("/api/ops", "config:ops:update", put(admin::save_ops)),
        send("/api/history/rebuild", "report:history:update", post(admin::reload)),
        send("/api/metrics", "metric:upload:create", post(admin::upload_metrics)),
        query("/api/session", "auth:session:query", get(admin::session)),
        send("/api/login", "auth:session:create", post(admin::login)),
        send("/api/logout", "auth:session:delete", post(admin::logout)),
        query("/api/logview", "logview:message:query", get(logview::query)),
        query("/api/trace", "logview:trace:query", get(logview::trace)),
        query("/api/cluster/logview", "cluster:peer:query", get(logview::cluster_frame)),
        query("/api/config", "config:runtime:query", get(config::query)),
        Route {
            method: Method::PUT,
            path: "/api/config",
            permission: "config:runtime:update",
            handler: put(config::update).layer(DefaultBodyLimit::max(MAX_CONFIG_BYTES)),
        },
        query("/cat/s/router", "router:config:query", get(client_router::router)),
        query("/cat/s/launch", "router:config:query", get(client_router::launch)),
        query("/health/live", "system:health:query", get(health::live)),
        query("/health/ready", "system:health:query", get(health::ready)),
    ]
}

pub fn router(app: AppState) -> anyhow::Result<Router> {
    let routes = routes();
    for denied in &app.settings.denied_permissions {
        ensure!(routes.iter().any(|route| route.permission == denied), "CAT_DENIED_PERMISSIONS 里的权限码不存在: {denied}");
    }
    let mut router = Router::new();
    for route in routes {
        router = router.route(route.path, guarded(&app, route.permission, route.handler));
    }
    let console = console(&app.settings.web_dir);
    for page in PAGES {
        let index = console.clone().map_request(|mut request: Request| {
            *request.uri_mut() = Uri::from_static("/");
            request
        });
        router = router.route(page, get_service(index));
    }
    Ok(router
        .method_not_allowed_fallback(async || ApiError::Http(StatusCode::METHOD_NOT_ALLOWED, "Method Not Allowed".into()))
        .fallback_service(console)
        .layer(middleware::from_fn(security_headers))
        .with_state(app))
}

fn console(web_dir: &Path) -> ServeDir<MethodRouter> {
    if !web_dir.join("index.html").is_file() {
        tracing::warn!(web_dir = %web_dir.display(), "没有找到控制台页面，只提供接口。检查 CAT_WEB_DIR");
    }
    let not_found = axum::routing::any(async || ApiError::Http(StatusCode::NOT_FOUND, "Not Found".into()));
    ServeDir::new(web_dir).call_fallback_on_method_not_allowed(true).fallback(not_found)
}

/// 把 `reportType=custom&end=…` 合成 `reportType=custom_…`，这样所有报表接口共用一处解析。
fn with_custom_end(uri: &Uri) -> Option<Uri> {
    let query = uri.query()?;
    if !query.contains("reportType=custom") {
        return None;
    }
    let end = query.split('&').find_map(|p| p.strip_prefix("end="))?;
    let merged: Vec<String> = query.split('&').map(|p| if p == "reportType=custom" { format!("reportType=custom_{end}") } else { p.to_owned() }).collect();
    format!("{}?{}", uri.path(), merged.join("&")).parse().ok()
}

async fn security_headers(mut request: Request, next: Next) -> Response {
    let is_api = request.uri().path().starts_with("/api/");
    if is_api && let Some(uri) = with_custom_end(request.uri()) {
        *request.uri_mut() = uri;
    }
    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    headers.insert(X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    headers.insert(X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    if is_api {
        headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    }
    response
}

/// Python 客户端发 `Get http://host:port/path HTTP/1.0` 和没有冒号的 `Host 127.0.0.1`。
fn normalize(mut request: Request) -> Request {
    if request.method().as_str().eq_ignore_ascii_case("GET") {
        *request.method_mut() = Method::GET;
    }
    if request.uri().authority().is_some() {
        let path = request.uri().path_and_query().cloned();
        *request.uri_mut() = path.map(Uri::from).unwrap_or_default();
    }
    request
}

/// 不用 `axum::serve`，因为它不能打开 `ignore_invalid_headers`。取消后已有请求最多再等 500 毫秒。
pub async fn serve(listener: TcpListener, router: Router, shutdown: CancellationToken) {
    let connections = TaskTracker::new();
    loop {
        let accepted = tokio::select! {
            () = shutdown.cancelled() => break,
            accepted = listener.accept() => accepted,
        };
        let socket = match accepted {
            Ok((socket, _)) => socket,
            Err(error) => {
                tracing::warn!("接受 HTTP 连接失败: {error}");
                sleep(Duration::from_millis(50)).await;
                continue;
            }
        };
        let _ = socket.set_nodelay(true);
        let (router, shutdown) = (router.clone(), shutdown.clone());
        connections.spawn(async move {
            let service = hyper::service::service_fn(move |r: hyper::Request<hyper::body::Incoming>| router.clone().oneshot(normalize(r.map(Body::new))));
            let connection = hyper::server::conn::http1::Builder::new()
                .timer(TokioTimer::new())
                .header_read_timeout(Duration::from_secs(10))
                .ignore_invalid_headers(true)
                .serve_connection(TokioIo::new(socket), service);
            let mut connection = std::pin::pin!(connection);
            tokio::select! {
                _ = connection.as_mut() => {}
                () = shutdown.cancelled() => {
                    connection.as_mut().graceful_shutdown();
                    let _ = timeout(DRAIN, connection).await;
                }
            }
        });
    }
    connections.close();
    connections.wait().await;
}
