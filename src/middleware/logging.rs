use axum::{extract::Request, middleware::Next, response::Response};
use std::time::Instant;
use tracing::info;

/// Logs method, path, status, and latency for every request.
pub async fn request_logging_middleware(req: Request, next: Next) -> Response {
    let method = req.method().clone();
    let path = req.uri().path().to_owned();
    let start = Instant::now();

    let resp = next.run(req).await;

    let latency = start.elapsed();
    let status = resp.status().as_u16();

    info!(
        method = %method,
        path = %path,
        status = status,
        latency_ms = latency.as_millis(),
        "request"
    );

    resp
}
