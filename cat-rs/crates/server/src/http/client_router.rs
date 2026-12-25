//! 两个客户端启动和运行时拉取的路由。格式由客户端决定，不能包成统一响应。
use std::collections::HashMap;

use axum::extract::rejection::QueryRejection;
use axum::extract::{Query, State};
use axum::http::header::CONTENT_TYPE;
use axum::response::IntoResponse;

use crate::app::AppState;

const START_TYPES: &str = "Cache.;Squirrel.";
const MATCH_TYPES: &str = "SQL";

/// 参数解析失败时按没有参数处理，因为客户端拿不到路由就会停止上报。
pub async fn router(State(app): State<AppState>, query: Result<Query<HashMap<String, String>>, QueryRejection>) -> impl IntoResponse {
    let runtime = app.runtime();
    let routers = format!("{}:{};", runtime.advertise_ip, app.settings.tcp_port);
    let sample = format!("{:?}", runtime.sample);
    let body = if query.is_ok_and(|q| q.get("op").is_some_and(|op| op == "json")) {
        format!(
            r#"{{"kvs":{{"routers":"{routers}","sample":"{sample}","block":"false","startTransactionTypes":"{START_TYPES}","matchTransactionTypes":"{MATCH_TYPES}"}}}}"#
        )
    } else {
        format!(
            r#"<?xml version="1.0" encoding="utf-8"?>
<property-config>
   <property id="routers" value="{routers}"/>
   <property id="sample" value="{sample}"/>
   <property id="block" value="false"/>
   <property id="startTransactionTypes" value="{START_TYPES}"/>
   <property id="matchTransactionTypes" value="{MATCH_TYPES}"/>
</property-config>
"#
        )
    };
    ([(CONTENT_TYPE, "text/plain;charset=UTF-8")], body)
}

pub async fn launch(State(app): State<AppState>) -> impl IntoResponse {
    let (ip, tcp_port, http_port) = (app.runtime().advertise_ip, app.settings.tcp_port, app.settings.http_port);
    let body = format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
<config mode="client">
   <servers>
      <server ip="{ip}" port="{tcp_port}" http-port="{http_port}"/>
   </servers>
</config>
"#
    );
    ([(CONTENT_TYPE, "application/xml;charset=UTF-8")], body)
}
