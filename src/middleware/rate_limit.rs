use axum::{
    Json,
    extract::Request,
    http::StatusCode,
    middleware::Next,
    response::{IntoResponse, Response},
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allows_requests_within_limit() {
        let limiter = RateLimiter::new(3, Duration::from_secs(60));
        assert!(limiter.check("client-a"));
        assert!(limiter.check("client-a"));
        assert!(limiter.check("client-a"));
    }

    #[test]
    fn denies_requests_over_limit() {
        let limiter = RateLimiter::new(2, Duration::from_secs(60));
        assert!(limiter.check("client-b"));
        assert!(limiter.check("client-b"));
        // Third request should be denied
        assert!(!limiter.check("client-b"));
    }

    #[test]
    fn different_clients_have_independent_windows() {
        let limiter = RateLimiter::new(1, Duration::from_secs(60));
        assert!(limiter.check("client-c"));
        assert!(!limiter.check("client-c")); // over limit

        // A different client is not affected
        assert!(limiter.check("client-d"));
    }

    #[test]
    fn window_reset_allows_requests_again() {
        let limiter = RateLimiter::new(1, Duration::from_millis(1));
        assert!(limiter.check("client-e"));
        assert!(!limiter.check("client-e")); // over limit

        // Sleep past the 1ms window
        std::thread::sleep(Duration::from_millis(5));

        // Window should have reset
        assert!(limiter.check("client-e"));
    }

    #[test]
    fn zero_max_requests_denies_all() {
        // With max_requests=0, every request should be denied including the first.
        // The entry is initialised with count=0 and `0 < 0` is false, so false is
        // returned immediately without incrementing.
        let limiter = RateLimiter::new(0, Duration::from_secs(60));
        assert!(!limiter.check("brand-new-key"));
        assert!(!limiter.check("brand-new-key"));
    }

    #[test]
    fn single_request_limit_enforced() {
        let limiter = RateLimiter::new(1, Duration::from_secs(60));
        assert!(limiter.check("single"));
        assert!(!limiter.check("single"));
        assert!(!limiter.check("single"));
    }
}
