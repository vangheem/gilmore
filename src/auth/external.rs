//! HTTP external auth provider client.
//!
//! Sends a `POST /validate-request` to the configured base URL with the
//! incoming request's path, method, and headers, then returns the allow/deny
//! decision from the provider's JSON response.

use std::collections::HashMap;
use std::time::Duration;

use reqwest::Client;
use serde::{Deserialize, Serialize};

use crate::config::ExternalHttpAuthConfig;

use super::AuthError;

// ---------------------------------------------------------------------------
// Wire types
// ---------------------------------------------------------------------------

/// Body sent to the external auth provider.
#[derive(Debug, Serialize)]
pub struct ValidateRequestBody {
    pub path: String,
    pub method: String,
    pub headers: HashMap<String, String>,
}

/// Response body expected from the external auth provider.
#[derive(Debug, Deserialize)]
pub struct ValidateResponseBody {
    /// Whether the request is allowed to proceed.
    pub allowed: bool,

    /// Human-readable reason supplied when `allowed` is `false`.
    #[serde(default)]
    pub deny_reason: String,

    /// Arbitrary key/value context the provider wants to inject.
    /// The gateway forwards these as `X-Auth-Context-<Key>` headers.
    #[serde(default)]
    pub context: HashMap<String, String>,
}

// ---------------------------------------------------------------------------
// Validator
// ---------------------------------------------------------------------------

/// Calls an external HTTP auth provider to validate incoming requests.
///
/// A single `reqwest::Client` is shared across all requests (connection pool
/// reuse). The client is configured with the timeout from [`ExternalHttpAuthConfig`].
#[derive(Debug, Clone)]
pub struct ExternalHttpValidator {
    client: Client,
    /// Full URL including the `/validate-request` path segment.
    validate_url: String,
}

impl ExternalHttpValidator {
    /// Build a validator from the gateway config section.
    pub fn from_config(cfg: &ExternalHttpAuthConfig) -> Result<Self, AuthError> {
        let client = Client::builder()
            .timeout(Duration::from_millis(cfg.timeout_ms))
            .build()
            .map_err(|e| {
                AuthError::ExternalProvider(format!(
                    "failed to build HTTP client for external auth: {e}"
                ))
            })?;

        let base = cfg.url.trim_end_matches('/');
        let validate_url = format!("{base}/validate-request");

        Ok(Self {
            client,
            validate_url,
        })
    }

    /// Validate an incoming request.  Returns `Ok(context)` on success where
    /// `context` carries the extra key/value pairs the provider returned.
    /// Returns `Err(AuthError::ExternalProvider(_))` on denial or transport failure.
    pub async fn validate(
        &self,
        path: &str,
        method: &str,
        headers: &HashMap<String, String>,
    ) -> Result<HashMap<String, String>, AuthError> {
        let body = ValidateRequestBody {
            path: path.to_owned(),
            method: method.to_owned(),
            headers: headers.clone(),
        };

        let resp = self
            .client
            .post(&self.validate_url)
            .json(&body)
            .send()
            .await
            .map_err(|e| {
                AuthError::ExternalProvider(format!("HTTP auth provider request failed: {e}"))
            })?;

        if !resp.status().is_success() {
            return Err(AuthError::ExternalProvider(format!(
                "HTTP auth provider returned non-2xx status: {}",
                resp.status()
            )));
        }

        let decision: ValidateResponseBody = resp.json().await.map_err(|e| {
            AuthError::ExternalProvider(format!(
                "failed to parse HTTP auth provider response: {e}"
            ))
        })?;

        if decision.allowed {
            Ok(decision.context)
        } else {
            let reason = if decision.deny_reason.is_empty() {
                "denied by external auth provider".to_string()
            } else {
                decision.deny_reason
            };
            Err(AuthError::ExternalProvider(reason))
        }
    }
}

// ---------------------------------------------------------------------------
// Unit tests (no network — use a mock server via axum-test)
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Json, Router, routing::post};
    use axum_test::TestServer;
    use serde_json::json;

    /// Spin up a tiny in-process HTTP server that returns the given body.
    /// Returns the base URL string.
    async fn mock_auth_server(
        handler: impl Fn() -> serde_json::Value + Clone + Send + Sync + 'static,
        status: axum::http::StatusCode,
    ) -> (TestServer, String) {
        let handler = std::sync::Arc::new(handler);
        let app = Router::new().route(
            "/validate-request",
            post(move || {
                let handler = handler.clone();
                let status = status;
                async move {
                    (status, Json(handler()))
                }
            }),
        );

        // Use real HTTP transport so reqwest can reach a real network port.
        let server = TestServer::builder().http_transport().build(app);
        // server_address() returns an already-scheme-qualified URL (e.g. "http://127.0.0.1:PORT").
        let base_url = server.server_address().unwrap().to_string();
        // Trim trailing slash for consistency.
        let base_url = base_url.trim_end_matches('/').to_string();
        (server, base_url)
    }

    fn make_headers() -> HashMap<String, String> {
        let mut h = HashMap::new();
        h.insert("authorization".to_string(), "Bearer test-token".to_string());
        h
    }

    #[tokio::test]
    async fn allowed_response_returns_ok_with_context() {
        let (server, base_url) = mock_auth_server(
            || {
                json!({
                    "allowed": true,
                    "context": { "user_id": "42", "role": "admin" }
                })
            },
            axum::http::StatusCode::OK,
        )
        .await;

        let cfg = ExternalHttpAuthConfig {
            url: base_url,
            timeout_ms: 5000,
        };
        let validator = ExternalHttpValidator::from_config(&cfg).unwrap();

        let result = validator
            .validate("/api/resource", "GET", &make_headers())
            .await;

        assert!(result.is_ok(), "expected Ok, got {:?}", result);
        let ctx = result.unwrap();
        assert_eq!(ctx.get("user_id").unwrap(), "42");
        assert_eq!(ctx.get("role").unwrap(), "admin");

        drop(server);
    }

    #[tokio::test]
    async fn denied_response_returns_external_provider_error() {
        let (server, base_url) = mock_auth_server(
            || json!({ "allowed": false, "deny_reason": "token expired" }),
            axum::http::StatusCode::OK,
        )
        .await;

        let cfg = ExternalHttpAuthConfig {
            url: base_url,
            timeout_ms: 5000,
        };
        let validator = ExternalHttpValidator::from_config(&cfg).unwrap();

        let result = validator
            .validate("/api/resource", "GET", &make_headers())
            .await;

        assert!(result.is_err());
        let err = result.unwrap_err();
        assert!(
            matches!(err, AuthError::ExternalProvider(ref msg) if msg.contains("token expired")),
            "unexpected error: {err:?}"
        );

        drop(server);
    }

    #[tokio::test]
    async fn non_2xx_response_returns_external_provider_error() {
        let (server, base_url) = mock_auth_server(
            || json!({ "error": "internal" }),
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
        )
        .await;

        let cfg = ExternalHttpAuthConfig {
            url: base_url,
            timeout_ms: 5000,
        };
        let validator = ExternalHttpValidator::from_config(&cfg).unwrap();

        let result = validator
            .validate("/api/resource", "GET", &make_headers())
            .await;

        assert!(result.is_err());
        let err = result.unwrap_err();
        assert!(
            matches!(err, AuthError::ExternalProvider(ref msg) if msg.contains("500")),
            "unexpected error: {err:?}"
        );

        drop(server);
    }

    #[tokio::test]
    async fn denied_without_reason_uses_default_message() {
        let (server, base_url) = mock_auth_server(
            || json!({ "allowed": false }),
            axum::http::StatusCode::OK,
        )
        .await;

        let cfg = ExternalHttpAuthConfig {
            url: base_url,
            timeout_ms: 5000,
        };
        let validator = ExternalHttpValidator::from_config(&cfg).unwrap();

        let result = validator
            .validate("/api/resource", "GET", &make_headers())
            .await;

        assert!(result.is_err());
        let err = result.unwrap_err();
        assert!(
            matches!(err, AuthError::ExternalProvider(ref msg) if msg.contains("denied by external auth provider")),
            "unexpected error: {err:?}"
        );

        drop(server);
    }
}
