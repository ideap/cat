use axum::extract::Request;
use axum::http::StatusCode;
use axum::middleware::{self, Next};
use axum::response::IntoResponse;
use axum::routing::MethodRouter;

use super::response::ApiError;
use crate::app::AppState;

pub fn guarded(app: &AppState, permission: &'static str, route: MethodRouter<AppState>) -> MethodRouter<AppState> {
    let settings = app.settings.clone();
    route.route_layer(middleware::from_fn(move |request: Request, next: Next| {
        let denied = settings.denied_permissions.contains(permission);
        let protected = permission.ends_with(":update") || permission == "alert:rule:query";
        let cookie = request.headers().get(axum::http::header::COOKIE).and_then(|v| v.to_str().ok());
        let anonymous = protected && !crate::auth::allowed(&settings, cookie);
        async move {
            if denied {
                ApiError::Http(StatusCode::FORBIDDEN, format!("没有权限: {permission}")).into_response()
            } else if anonymous {
                ApiError::Http(StatusCode::UNAUTHORIZED, "请先登录".into()).into_response()
            } else {
                next.run(request).await
            }
        }
    }))
}
