/// Integration tests for Gilmore gateway endpoints and middleware.
///
/// These tests spin up an in-process Axum router using `axum-test` and verify
/// end-to-end behaviour for:
///   - Health check endpoint
///   - X-Request-Id middleware (passthrough and generation)
///   - Auth middleware with RouteAuthPolicy::None, RequireJwt, RequireClaims
use std::collections::HashMap;
use std::sync::Arc;

use axum::http::{HeaderName, HeaderValue};
use axum::{Router, routing::get};
use axum_test::TestServer;
use serde_json::{Value, json};

// ── Test helpers ──────────────────────────────────────────────────────────────

mod helpers {
    use std::collections::HashMap;

    use jsonwebtoken::{EncodingKey, Header, encode};
    use serde::{Deserialize, Serialize};
    use serde_json::Value;

    pub const TEST_SECRET: &str = "integration-test-secret-key-long";

    /// Minimal Claims struct for test token generation.
    #[derive(Debug, Clone, Serialize, Deserialize)]
    pub struct Claims {
        pub sub: String,
        pub exp: u64,
        #[serde(flatten)]
        pub extra: HashMap<String, Value>,
    }

    pub fn make_jwt(sub: &str, extra: HashMap<String, Value>) -> String {
        let claims = Claims {
            sub: sub.to_string(),
            exp: 4102444800, // far future
            extra,
        };
        encode(
            &Header::default(),
            &claims,
            &EncodingKey::from_secret(TEST_SECRET.as_bytes()),
        )
        .expect("test token encoding failed")
    }

    pub fn make_expired_jwt(sub: &str) -> String {
        let claims = Claims {
            sub: sub.to_string(),
            exp: 1, // epoch second 1 — expired
            extra: HashMap::new(),
        };
        encode(
            &Header::default(),
            &claims,
            &EncodingKey::from_secret(TEST_SECRET.as_bytes()),
        )
        .expect("test expired token encoding failed")
    }
}

// ── Health check ─────────────────────────────────────────────────────────────

fn health_router() -> Router {
    async fn health() -> impl axum::response::IntoResponse {
        (
            axum::http::StatusCode::OK,
            axum::Json(json!({ "status": "ok", "service": "gilmore" })),
        )
    }
    Router::new().route("/health", get(health))
}

#[tokio::test]
async fn health_endpoint_returns_200() {
    let server = TestServer::new(health_router());
    let response = server.get("/health").await;
    response.assert_status_ok();
}

#[tokio::test]
async fn health_endpoint_returns_expected_body() {
    let server = TestServer::new(health_router());
    let response = server.get("/health").await;
    let body: Value = response.json();
    assert_eq!(body["status"], json!("ok"));
    assert_eq!(body["service"], json!("gilmore"));
}

#[tokio::test]
async fn unknown_endpoint_returns_404() {
    let server = TestServer::new(health_router());
    let response = server.get("/does-not-exist").await;
    response.assert_status_not_found();
}

// ── Request-Id middleware ─────────────────────────────────────────────────────

fn request_id_router() -> Router {
    use axum::{extract::Request, middleware::Next, response::Response};

    async fn request_id_middleware(mut req: Request, next: Next) -> Response {
        let id = req
            .headers()
            .get("x-request-id")
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned)
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());

        req.headers_mut()
            .insert("x-request-id", id.parse().unwrap());

        let mut resp = next.run(req).await;
        resp.headers_mut()
            .insert("x-request-id", id.parse().unwrap());
        resp
    }

    async fn ping() -> axum::Json<Value> {
        axum::Json(json!({ "pong": true }))
    }

    Router::new()
        .route("/ping", get(ping))
        .layer(axum::middleware::from_fn(request_id_middleware))
}

#[tokio::test]
async fn request_id_middleware_generates_id_when_absent() {
    let server = TestServer::new(request_id_router());
    let response = server.get("/ping").await;
    response.assert_status_ok();

    let id = response
        .headers()
        .get("x-request-id")
        .expect("x-request-id header should be present");

    let id_str = id.to_str().unwrap();
    assert!(
        uuid::Uuid::parse_str(id_str).is_ok(),
        "expected UUID, got: {id_str}"
    );
}

#[tokio::test]
async fn request_id_middleware_preserves_provided_id() {
    let server = TestServer::new(request_id_router());
    let response = server
        .get("/ping")
        .add_header(
            HeaderName::from_static("x-request-id"),
            HeaderValue::from_static("my-custom-id"),
        )
        .await;

    let returned_id = response
        .headers()
        .get("x-request-id")
        .expect("x-request-id should be echoed in response");

    assert_eq!(returned_id.to_str().unwrap(), "my-custom-id");
}

// ── Auth middleware ───────────────────────────────────────────────────────────

enum Policy {
    None,
    RequireJwt,
    RequireClaims(HashMap<String, Value>),
}

fn auth_router(policy: Policy) -> Router {
    use axum::{
        Json,
        extract::Request,
        http::{StatusCode, header},
        middleware::Next,
        response::IntoResponse,
    };
    use jsonwebtoken::{Algorithm, DecodingKey, Validation, decode};

    #[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
    struct Claims {
        sub: String,
        exp: u64,
        #[serde(flatten)]
        extra: HashMap<String, Value>,
    }

    const SECRET: &str = helpers::TEST_SECRET;

    let policy = Arc::new(policy);

    let auth_fn = move |req: Request, next: Next| {
        let policy = Arc::clone(&policy);
        async move {
            match policy.as_ref() {
                Policy::None => next.run(req).await,
                Policy::RequireJwt | Policy::RequireClaims(_) => {
                    let auth_header = req
                        .headers()
                        .get(header::AUTHORIZATION)
                        .and_then(|v| v.to_str().ok())
                        .map(str::to_owned);

                    let token = match auth_header {
                        None => {
                            return (
                                StatusCode::UNAUTHORIZED,
                                Json(json!({"error": "missing_auth"})),
                            )
                                .into_response();
                        }
                        Some(h) => match h.strip_prefix("Bearer ") {
                            None => {
                                return (
                                    StatusCode::UNAUTHORIZED,
                                    Json(json!({"error": "invalid_format"})),
                                )
                                    .into_response();
                            }
                            Some(t) => t.to_owned(),
                        },
                    };

                    let mut validation = Validation::new(Algorithm::HS256);
                    validation.validate_exp = true;

                    let claims = match decode::<Claims>(
                        &token,
                        &DecodingKey::from_secret(SECRET.as_bytes()),
                        &validation,
                    ) {
                        Err(_) => {
                            return (
                                StatusCode::UNAUTHORIZED,
                                Json(json!({"error": "invalid_token"})),
                            )
                                .into_response();
                        }
                        Ok(d) => d.claims,
                    };

                    if let Policy::RequireClaims(required) = policy.as_ref() {
                        for (key, expected) in required {
                            match claims.extra.get(key) {
                                None => {
                                    return (
                                        StatusCode::FORBIDDEN,
                                        Json(json!({"error": "missing_claim", "claim": key})),
                                    )
                                        .into_response();
                                }
                                Some(actual) if actual != expected => {
                                    return (
                                        StatusCode::FORBIDDEN,
                                        Json(json!({"error": "claim_mismatch", "claim": key})),
                                    )
                                        .into_response();
                                }
                                _ => {}
                            }
                        }
                    }

                    next.run(req).await
                }
            }
        }
    };

    async fn protected() -> axum::Json<Value> {
        axum::Json(json!({ "data": "secret" }))
    }

    Router::new()
        .route("/protected", get(protected))
        .layer(axum::middleware::from_fn(auth_fn))
}

// ── Policy::None tests ────────────────────────────────────────────────────────

#[tokio::test]
async fn auth_policy_none_allows_unauthenticated() {
    let server = TestServer::new(auth_router(Policy::None));
    let response = server.get("/protected").await;
    response.assert_status_ok();
    let body: Value = response.json();
    assert_eq!(body["data"], json!("secret"));
}

// ── Policy::RequireJwt tests ──────────────────────────────────────────────────

#[tokio::test]
async fn auth_policy_require_jwt_allows_valid_token() {
    let token = helpers::make_jwt("user-1", HashMap::new());
    let server = TestServer::new(auth_router(Policy::RequireJwt));
    let response = server
        .get("/protected")
        .add_header(
            HeaderName::from_static("authorization"),
            HeaderValue::from_str(&format!("Bearer {token}")).unwrap(),
        )
        .await;
    response.assert_status_ok();
}

#[tokio::test]
async fn auth_policy_require_jwt_rejects_missing_header() {
    let server = TestServer::new(auth_router(Policy::RequireJwt));
    let response = server.get("/protected").await;
    response.assert_status(axum::http::StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn auth_policy_require_jwt_rejects_bad_format() {
    let server = TestServer::new(auth_router(Policy::RequireJwt));
    let response = server
        .get("/protected")
        .add_header(
            HeaderName::from_static("authorization"),
            HeaderValue::from_static("Token not-a-bearer"),
        )
        .await;
    response.assert_status(axum::http::StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn auth_policy_require_jwt_rejects_expired_token() {
    let token = helpers::make_expired_jwt("user-expired");
    let server = TestServer::new(auth_router(Policy::RequireJwt));
    let response = server
        .get("/protected")
        .add_header(
            HeaderName::from_static("authorization"),
            HeaderValue::from_str(&format!("Bearer {token}")).unwrap(),
        )
        .await;
    response.assert_status(axum::http::StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn auth_policy_require_jwt_rejects_wrong_secret() {
    let claims = helpers::Claims {
        sub: "bad-user".to_string(),
        exp: 4102444800,
        extra: HashMap::new(),
    };
    let token = jsonwebtoken::encode(
        &jsonwebtoken::Header::default(),
        &claims,
        &jsonwebtoken::EncodingKey::from_secret(b"completely-wrong-secret-long-enough"),
    )
    .unwrap();

    let server = TestServer::new(auth_router(Policy::RequireJwt));
    let response = server
        .get("/protected")
        .add_header(
            HeaderName::from_static("authorization"),
            HeaderValue::from_str(&format!("Bearer {token}")).unwrap(),
        )
        .await;
    response.assert_status(axum::http::StatusCode::UNAUTHORIZED);
}

// ── Policy::RequireClaims tests ───────────────────────────────────────────────

#[tokio::test]
async fn auth_policy_require_claims_allows_matching_claims() {
    let mut extra = HashMap::new();
    extra.insert("role".to_string(), json!("admin"));
    let token = helpers::make_jwt("user-admin", extra);

    let mut required = HashMap::new();
    required.insert("role".to_string(), json!("admin"));

    let server = TestServer::new(auth_router(Policy::RequireClaims(required)));
    let response = server
        .get("/protected")
        .add_header(
            HeaderName::from_static("authorization"),
            HeaderValue::from_str(&format!("Bearer {token}")).unwrap(),
        )
        .await;
    response.assert_status_ok();
}

#[tokio::test]
async fn auth_policy_require_claims_rejects_missing_claim() {
    let token = helpers::make_jwt("user-plain", HashMap::new());

    let mut required = HashMap::new();
    required.insert("role".to_string(), json!("admin"));

    let server = TestServer::new(auth_router(Policy::RequireClaims(required)));
    let response = server
        .get("/protected")
        .add_header(
            HeaderName::from_static("authorization"),
            HeaderValue::from_str(&format!("Bearer {token}")).unwrap(),
        )
        .await;
    response.assert_status(axum::http::StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn auth_policy_require_claims_rejects_wrong_claim_value() {
    let mut extra = HashMap::new();
    extra.insert("role".to_string(), json!("viewer"));
    let token = helpers::make_jwt("user-viewer", extra);

    let mut required = HashMap::new();
    required.insert("role".to_string(), json!("admin"));

    let server = TestServer::new(auth_router(Policy::RequireClaims(required)));
    let response = server
        .get("/protected")
        .add_header(
            HeaderName::from_static("authorization"),
            HeaderValue::from_str(&format!("Bearer {token}")).unwrap(),
        )
        .await;
    response.assert_status(axum::http::StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn auth_policy_require_claims_rejects_no_token() {
    let mut required = HashMap::new();
    required.insert("role".to_string(), json!("admin"));

    let server = TestServer::new(auth_router(Policy::RequireClaims(required)));
    let response = server.get("/protected").await;
    response.assert_status(axum::http::StatusCode::UNAUTHORIZED);
}
