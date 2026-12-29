use axum::extract::Request;
use axum::http::StatusCode;
use axum::middleware::{self, Next};
use axum::response::IntoResponse;
use axum::routing::MethodRouter;

use super::response::ApiError;
use crate::app::AppState;
use crate::report::service::PEER_HEADER;

pub fn guarded(app: &AppState, permission: &'static str, route: MethodRouter<AppState>) -> MethodRouter<AppState> {
    let app = app.clone();
    route.route_layer(middleware::from_fn(move |request: Request, next: Next| {
        let settings = &app.settings;
        let header = |name| request.headers().get(name).and_then(|v: &axum::http::HeaderValue| v.to_str().ok());
        let forbidden = || Some(ApiError::Http(StatusCode::FORBIDDEN, format!("没有权限: {permission}")));
        let refused = if settings.denied_permissions.contains(permission) {
            forbidden()
        } else if settings.admin.is_none() {
            None
        } else if permission.starts_with("cluster:peer:") {
            if crate::auth::is_peer(settings, header(PEER_HEADER).unwrap_or_default()) { None } else { forbidden() }
        } else {
            let access = app.access();
            let required = access.required(permission);
            match (required > 0).then(|| crate::auth::session(settings, &access, header("cookie"))) {
                None => None,
                Some(None) => Some(ApiError::Http(StatusCode::UNAUTHORIZED, "请先登录".into())),
                Some(Some((_, role))) => {
                    if role >= required {
                        None
                    } else {
                        forbidden()
                    }
                }
            }
        };
        async move {
            match refused {
                Some(error) => error.into_response(),
                None => next.run(request).await,
            }
        }
    }))
}
