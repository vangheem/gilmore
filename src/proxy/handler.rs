use super::{ProxyError, UpstreamRegistry};
use crate::observability;
use axum::{
    body::Body,
    extract::{Request, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use bytes::Bytes;
use std::sync::Arc;
use tracing::{debug, instrument, warn};

/// Axum handler state for the reverse proxy.
#[derive(Clone)]
pub struct ProxyState {
    pub registry: Arc<UpstreamRegistry>,
    pub upstream_name: String,
}

/// Generic reverse-proxy handler.
///
/// Forwards the incoming request to the configured upstream, stripping
/// hop-by-hop headers and propagating the response verbatim.
#[instrument(skip_all, fields(upstream = %state.upstream_name))]
pub async fn proxy_handler(State(state): State<ProxyState>, req: Request) -> Response {
    match forward(state, req).await {
        Ok(resp) => resp,
        Err(err) => {
            warn!("proxy error: {err}");
            proxy_error_response(err)
        }
    }
}

async fn forward(state: ProxyState, req: Request) -> Result<Response, ProxyError> {
    let upstream = state.registry.get(&state.upstream_name)?;

    let path_and_query = req
        .uri()
        .path_and_query()
        .map(|pq| pq.as_str())
        .unwrap_or("/");

    let target_url = upstream.url_for(path_and_query);
    debug!("forwarding to {target_url}");

    let method = reqwest::Method::from_bytes(req.method().as_str().as_bytes())
        .map_err(|e| ProxyError::RequestFailed(e.to_string()))?;

    let headers = forward_headers(req.headers());

    let body_bytes: Bytes = axum::body::to_bytes(req.into_body(), usize::MAX)
        .await
        .map_err(|e| ProxyError::RequestFailed(e.to_string()))?;

    let upstream_resp = upstream
        .client
        .request(method, &target_url)
        .headers(headers)
        .body(body_bytes)
        .send()
        .await
        .map_err(|e| {
            if e.is_timeout() {
                ProxyError::Timeout
            } else {
                ProxyError::RequestFailed(e.to_string())
            }
        })?;

    let status = upstream_resp.status();
    let resp_headers = upstream_resp.headers().clone();
    let resp_bytes = upstream_resp
        .bytes()
        .await
        .map_err(|e| ProxyError::RequestFailed(e.to_string()))?;

    let mut builder = axum::http::Response::builder().status(status.as_u16());

    for (key, value) in &resp_headers {
        if !is_hop_by_hop(key.as_str()) {
            builder = builder.header(key, value);
        }
    }

    builder
        .body(Body::from(resp_bytes))
        .map_err(|e| ProxyError::RequestFailed(e.to_string()))
}

/// Copy headers from the incoming request, skipping hop-by-hop headers.
fn forward_headers(incoming: &HeaderMap) -> reqwest::header::HeaderMap {
    let mut out = reqwest::header::HeaderMap::new();
    for (key, value) in incoming {
        if !is_hop_by_hop(key.as_str())
            && let (Ok(k), Ok(v)) = (
                reqwest::header::HeaderName::from_bytes(key.as_str().as_bytes()),
                reqwest::header::HeaderValue::from_bytes(value.as_bytes()),
            )
        {
            out.insert(k, v);
        }
    }
    observability::inject_trace_context_reqwest(&mut out);
    out
}

fn is_hop_by_hop(name: &str) -> bool {
    matches!(
        name.to_lowercase().as_str(),
        "connection"
            | "keep-alive"
            | "proxy-authenticate"
            | "proxy-authorization"
            | "te"
            | "trailers"
            | "transfer-encoding"
            | "upgrade"
    )
}

fn proxy_error_response(err: ProxyError) -> Response {
    let status = match &err {
        ProxyError::UpstreamNotFound(_) => StatusCode::BAD_GATEWAY,
        ProxyError::Timeout => StatusCode::GATEWAY_TIMEOUT,
        ProxyError::UpstreamError { status, .. } => {
            StatusCode::from_u16(*status).unwrap_or(StatusCode::BAD_GATEWAY)
        }
        ProxyError::RequestFailed(_) => StatusCode::BAD_GATEWAY,
    };

    (
        status,
        axum::Json(serde_json::json!({ "error": err.to_string() })),
    )
        .into_response()
}
