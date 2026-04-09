use reqwest::{Client, StatusCode};
use serde_json::Value;

fn gateway_url() -> String {
    std::env::var("GILMORE_E2E_BASE_URL").unwrap_or_else(|_| "http://127.0.0.1:8080".to_string())
}

// ---------------------------------------------------------------------------
// Baseline health + federated tests
// ---------------------------------------------------------------------------

#[tokio::test]
#[ignore = "runs against docker compose full stack"]
async fn health_endpoint_reports_gateway_status() {
    let response = reqwest::get(format!("{}/health", gateway_url()))
        .await
        .expect("health request should succeed");

    assert_eq!(response.status(), StatusCode::OK);

    let body: Value = response.json().await.expect("health body should be json");
    assert_eq!(body["status"], "ok");
    assert_eq!(body["service"], "gilmore");
}

#[tokio::test]
#[ignore = "runs against docker compose full stack"]
async fn federated_user_endpoint_returns_merged_response() {
    let response = reqwest::get(format!("{}/users/1", gateway_url()))
        .await
        .expect("user request should succeed");

    assert_eq!(response.status(), StatusCode::OK);

    let body: Value = response.json().await.expect("user body should be json");
    assert_eq!(body["id"], "1");
    assert_eq!(body["name"], "Isaac Newton");

    let reviews = body["reviews"]
        .as_array()
        .expect("reviews should be an array");
    assert_eq!(reviews.len(), 2);
    assert_eq!(reviews[0]["product"]["name"], "Principia Mathematica");
    assert_eq!(
        reviews[1]["product"]["name"],
        "Relativity: The Special and General Theory"
    );
}

#[tokio::test]
#[ignore = "runs against docker compose full stack"]
async fn unknown_route_returns_not_found() {
    let response = reqwest::get(format!("{}/does-not-exist", gateway_url()))
        .await
        .expect("not found request should succeed");

    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}

// ---------------------------------------------------------------------------
// External HTTP auth provider tests
//
// These tests run against the `full-auth` Docker Compose profile which starts
// gilmore with `gilmore.docker-http-auth.yaml` (routes /auth-protected/* behind
// `require_external_http`) alongside the example HTTP auth provider.
//
// The example provider (`docker/example-auth-providers/http-auth-server.js`)
// allows requests with `Authorization: Bearer valid-token` and denies all
// others.
// ---------------------------------------------------------------------------

/// A request carrying the correct bearer token should be forwarded to the
/// upstream and return a successful response.
#[tokio::test]
#[ignore = "runs against docker compose full-auth profile"]
async fn external_http_auth_allows_valid_token() {
    let client = Client::new();
    let response = client
        .get(format!("{}/auth-protected/users/1", gateway_url()))
        .header("Authorization", "Bearer valid-token")
        .send()
        .await
        .expect("request should succeed");

    assert_eq!(
        response.status(),
        StatusCode::OK,
        "expected 200, got {}",
        response.status()
    );

    let body: Value = response.json().await.expect("body should be json");
    // The upstream (users-service) returns at least an `id` field
    assert!(
        body.get("id").is_some(),
        "expected upstream response with id field, got: {body}"
    );
}

/// A request with a wrong token must be rejected with 401 by the gateway
/// (before ever reaching the upstream).
#[tokio::test]
#[ignore = "runs against docker compose full-auth profile"]
async fn external_http_auth_rejects_invalid_token() {
    let client = Client::new();
    let response = client
        .get(format!("{}/auth-protected/users/1", gateway_url()))
        .header("Authorization", "Bearer wrong-token")
        .send()
        .await
        .expect("request should succeed");

    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);

    let body: Value = response.json().await.expect("body should be json");
    assert_eq!(body["error"], "external_auth_denied");
}

/// A request with no Authorization header must also be rejected with 401.
#[tokio::test]
#[ignore = "runs against docker compose full-auth profile"]
async fn external_http_auth_rejects_missing_token() {
    let response = reqwest::get(format!("{}/auth-protected/users/1", gateway_url()))
        .await
        .expect("request should succeed");

    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);

    let body: Value = response.json().await.expect("body should be json");
    assert_eq!(body["error"], "external_auth_denied");
}

/// Routes NOT covered by the `require_external_http` policy remain accessible
/// without authentication (federated routes use `auth: none`).
#[tokio::test]
#[ignore = "runs against docker compose full-auth profile"]
async fn external_http_auth_unprotected_route_remains_accessible() {
    let response = reqwest::get(format!("{}/users/1", gateway_url()))
        .await
        .expect("request should succeed");

    // The federated route is open — expect 200 (or at worst 404 if the
    // federated engine isn't wired in this config).
    assert_ne!(
        response.status(),
        StatusCode::UNAUTHORIZED,
        "open federated route should not require auth"
    );
}

/// Verify the auth provider injects context headers into the upstream request.
/// The upstream echoes request headers in a debug endpoint — if you have one,
/// use it here.  This test checks the gateway responds 200 (not auth error)
/// and leaves detailed context-header assertions to the unit tests.
#[tokio::test]
#[ignore = "runs against docker compose full-auth profile"]
async fn external_http_auth_context_headers_propagated_on_allowed_request() {
    let client = Client::new();
    let response = client
        .get(format!("{}/auth-protected/users/1", gateway_url()))
        .header("Authorization", "Bearer valid-token")
        .send()
        .await
        .expect("request should succeed");

    // The important assertion is that the gateway did not deny the request.
    // The context headers (X-Auth-Context-User-Id etc.) are forwarded to the
    // upstream; their presence in the upstream response is upstream-dependent.
    assert_eq!(response.status(), StatusCode::OK);
}
