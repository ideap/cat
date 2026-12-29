//! 两个客户端启动和运行时拉取的路由。格式由客户端决定，不能包成统一响应。
use std::collections::HashMap;

use axum::extract::rejection::QueryRejection;
use axum::extract::{Query, State};
use axum::http::header::CONTENT_TYPE;
use axum::response::IntoResponse;

use crate::app::AppState;

/// 参数解析失败时按没有参数处理，因为客户端拿不到路由就会停止上报。
pub async fn router(State(app): State<AppState>, query: Result<Query<HashMap<String, String>>, QueryRejection>) -> impl IntoResponse {
    let runtime = app.runtime();
    let query = query.map(|q| q.0).unwrap_or_default();
    let domain = query.get("domain").map_or("", String::as_str);
    let ops = app.ops();
    let policy = ops.policy(domain, query.get("ip").map_or("", String::as_str));
    let block = policy.is_some_and(|p| p.block);
    let (start, matched, backup) = (&ops.router.start_types, &ops.router.match_types, &ops.router.backup);
    let nodes = crate::cluster::routes(&app, domain, policy);
    let mut routers: String = if nodes.is_empty() {
        format!("{}:{};", runtime.advertise_ip, app.settings.tcp_port)
    } else {
        nodes.iter().map(|n| format!("{}:{};", n.ip, n.tcp_port)).collect()
    };
    if !backup.is_empty() {
        routers = format!("{routers}{backup};");
    }
    let sample = ops.project(domain).and_then(|p| p.sample).unwrap_or(runtime.sample);
    let sample = format!("{sample:?}");
    let body = if query.get("op").is_some_and(|op| op == "json") {
        format!(r#"{{"kvs":{{"routers":"{routers}","sample":"{sample}","block":"{block}","startTransactionTypes":"{start}","matchTransactionTypes":"{matched}"}}}}"#)
    } else {
        format!(
            r#"<?xml version="1.0" encoding="utf-8"?>
<property-config>
   <property id="routers" value="{routers}"/>
   <property id="sample" value="{sample}"/>
   <property id="block" value="{block}"/>
   <property id="startTransactionTypes" value="{start}"/>
   <property id="matchTransactionTypes" value="{matched}"/>
</property-config>
"#
        )
    };
    ([(CONTENT_TYPE, "text/plain;charset=UTF-8")], body)
}

pub async fn launch(State(app): State<AppState>) -> impl IntoResponse {
    let (ip, tcp_port, http_port) = (app.runtime().advertise_ip, app.settings.tcp_port, app.settings.http_port);
    let mut servers = format!(r#"      <server ip="{ip}" port="{tcp_port}" http-port="{http_port}"/>"#);
    let nodes: Vec<String> = crate::cluster::routes(&app, "", None)
        .iter()
        .filter_map(|n| {
            let url = reqwest::Url::parse(&n.http_url).ok()?;
            Some(format!(r#"      <server ip="{}" port="{}" http-port="{}"/>"#, n.ip, n.tcp_port, url.port_or_known_default()?))
        })
        .collect();
    if !nodes.is_empty() {
        servers = nodes.join("\n");
    }
    let body = format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
<config mode="client">
   <servers>
{servers}
   </servers>
</config>
"#
    );
    ([(CONTENT_TYPE, "application/xml;charset=UTF-8")], body)
}
