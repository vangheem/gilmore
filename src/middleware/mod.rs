use axum::{
    extract::Request,
    http::StatusCode,
    middleware::Next,
    response::{IntoResponse, Response},
};
use uuid::Uuid;

pub mod logging;
pub mod rate_limit;

pub use logging::request_logging_middleware;

/// Injects a unique `X-Request-Id` header if not already present.
pub async fn request_id_middleware(mut req: Request, next: Next) -> Response {
    let id = req
        .headers()
        .get("x-request-id")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned)
        .unwrap_or_else(|| Uuid::new_v4().to_string());

    req.headers_mut().insert(
        "x-request-id",
        id.parse().expect("uuid is valid header value"),
    );

    let mut resp = next.run(req).await;
    resp.headers_mut().insert(
        "x-request-id",
        id.parse().expect("uuid is valid header value"),
    );
    resp
}

/// Simple health-check endpoint — returns 200 OK with `{"status":"ok"}`.
pub async fn health_handler() -> impl IntoResponse {
    (
        StatusCode::OK,
        axum::Json(serde_json::json!({ "status": "ok", "service": "gilmore" })),
    )
}
