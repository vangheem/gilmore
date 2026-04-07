use axum::{
    extract::Request,
    http::StatusCode,
    middleware::Next,
    response::{IntoResponse, Response},
    Json,
};
use dashmap::DashMap;
use serde_json::json;
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

/// Simple in-memory sliding-window rate limiter keyed by client IP.
#[derive(Clone)]
pub struct RateLimiter {
    /// Map of client key → (window_start, request_count)
    state: Arc<DashMap<String, (Instant, u64)>>,
    max_requests: u64,
    window: Duration,
}

impl RateLimiter {
    pub fn new(max_requests: u64, window: Duration) -> Self {
        Self {
            state: Arc::new(DashMap::new()),
            max_requests,
            window,
        }
    }

    /// Returns true if the request should be allowed.
    pub fn check(&self, key: &str) -> bool {
        let now = Instant::now();
        let mut entry = self.state.entry(key.to_string()).or_insert((now, 0));

        let (window_start, count) = entry.value_mut();
        if now.duration_since(*window_start) > self.window {
            *window_start = now;
            *count = 1;
            return true;
        }

        if *count < self.max_requests {
            *count += 1;
            true
        } else {
            false
        }
    }
}

pub async fn rate_limit_middleware(
    limiter: Arc<RateLimiter>,
    req: Request,
    next: Next,
) -> Response {
    // Use forwarded IP or fallback key
    let client_key = req
        .headers()
        .get("x-forwarded-for")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("unknown")
        .to_string();

    if limiter.check(&client_key) {
        next.run(req).await
    } else {
        (
            StatusCode::TOO_MANY_REQUESTS,
            Json(json!({ "error": "rate_limit_exceeded" })),
        )
            .into_response()
    }
}
