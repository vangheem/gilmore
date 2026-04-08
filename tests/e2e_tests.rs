use reqwest::StatusCode;
use serde_json::Value;

fn gateway_url() -> String {
    std::env::var("GILMORE_E2E_BASE_URL").unwrap_or_else(|_| "http://127.0.0.1:8080".to_string())
}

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
