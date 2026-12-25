use axum::Json;
use axum::extract::rejection::{JsonRejection, QueryRejection};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Serialize;

#[derive(Serialize)]
pub struct ApiBody<T> {
    pub code: i32,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<T>,
}

pub type ApiResult<T> = Result<Json<ApiBody<T>>, ApiError>;

pub fn success<T>(data: T) -> ApiResult<T> {
    Ok(Json(ApiBody { code: 0, message: "ok".into(), data: Some(data) }))
}

#[derive(Debug)]
pub enum ApiError {
    /// 查询的内容不存在：HTTP 200、`code` 1，控制台依赖这个约定。
    NotFound(String),
    Http(StatusCode, String),
}

impl ApiError {
    pub fn bad_request(message: impl Into<String>) -> Self {
        Self::Http(StatusCode::BAD_REQUEST, message.into())
    }

    /// 具体原因只进日志，不返回给调用者。
    pub fn database(error: &anyhow::Error) -> Self {
        tracing::error!("数据库操作失败: {error:#}");
        Self::Http(StatusCode::SERVICE_UNAVAILABLE, "数据库暂时不可用".into())
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let (status, code, message) = match self {
            Self::NotFound(m) => (StatusCode::OK, 1, m),
            Self::Http(s, m) => (s, i32::from(s.as_u16()), m),
        };
        (status, Json(ApiBody::<()> { code, message, data: None })).into_response()
    }
}

impl From<QueryRejection> for ApiError {
    fn from(e: QueryRejection) -> Self {
        Self::Http(e.status(), e.body_text())
    }
}

impl From<JsonRejection> for ApiError {
    fn from(e: JsonRejection) -> Self {
        // axum 对“是 JSON 但类型不符”返回 422，接口约定是 400。
        let status = if e.status() == StatusCode::UNPROCESSABLE_ENTITY { StatusCode::BAD_REQUEST } else { e.status() };
        Self::Http(status, e.body_text())
    }
}
