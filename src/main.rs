#![allow(dead_code)]

use std::collections::HashMap;
use std::sync::Arc;

use anyhow::Context;
use axum::{
    Router,
    body::Body,
    extract::{Path, Request, State},
    middleware::from_fn_with_state,
    response::{IntoResponse, Response},
    routing::get,
};
use tower_http::trace::TraceLayer;
use tracing::Level;
use tracing::info;

mod auth;
mod composition;
mod config;
mod error;
mod federated;
mod middleware;
mod observability;
mod proxy;

use auth::{AuthState, ExternalHttpValidator, GrpcExternalValidator, JwksValidator, JwtValidator, middleware::auth_middleware};
use composition::CompositionEngine;
use config::{GatewayConfig, RouteAuthPolicy};
use federated::{FederatedEngine, SharedFederatedEngine};
use proxy::{ProxyState, UpstreamRegistry, proxy_handler};

// ---------------------------------------------------------------------------
// Composition handler
// ---------------------------------------------------------------------------

#[derive(Clone)]
struct CompositionState {
    engine: Arc<CompositionEngine>,
    route_config: Arc<config::CompositionRouteConfig>,
}

async fn composition_handler(State(state): State<CompositionState>, req: Request) -> Response {
    // Forward request headers to each upstream step (e.g. Authorization).
    let headers: HashMap<String, String> = req
        .headers()
        .iter()
        .filter_map(|(k, v)| v.to_str().ok().map(|s| (k.to_string(), s.to_string())))
        .collect();

    match state.engine.execute(&state.route_config, &headers).await {
        Ok(value) => axum::Json(value).into_response(),
        Err(err) => (
            axum::http::StatusCode::BAD_GATEWAY,
            axum::Json(serde_json::json!({ "error": err.to_string() })),
        )
            .into_response(),
    }
}

// ---------------------------------------------------------------------------
// Federated handler
// ---------------------------------------------------------------------------

#[derive(Clone)]
struct FederatedState {
    engine: SharedFederatedEngine,
}

/// Catch-all handler that delegates to the federated engine.
/// Matches any path like `/users/1`, `/products/2`, etc.
async fn federated_handler(
    State(state): State<FederatedState>,
    Path(path): Path<String>,
    req: Request,
) -> Response {
    let req_path = format!("/{path}");

    let headers: HashMap<String, String> = req
        .headers()
        .iter()
        .filter_map(|(k, v)| v.to_str().ok().map(|s| (k.to_string(), s.to_string())))
        .collect();

    match state.engine.handle(&req_path, &headers).await {
        Ok(value) => axum::Json(value).into_response(),
        Err(federated::FederatedError::NoMatch(_)) => (
            axum::http::StatusCode::NOT_FOUND,
            axum::Json(serde_json::json!({ "error": "not found" })),
        )
            .into_response(),
        Err(err) => (
            axum::http::StatusCode::BAD_GATEWAY,
            axum::Json(serde_json::json!({ "error": err.to_string() })),
        )
            .into_response(),
    }
}

// ---------------------------------------------------------------------------
// Helper: attach auth middleware to a router for a given policy
// ---------------------------------------------------------------------------

fn with_auth(router: Router, policy: RouteAuthPolicy, auth_state: Arc<AuthState>) -> Router {
    router.layer(from_fn_with_state(
        (Arc::clone(&auth_state), policy),
        |State((auth_state, policy)): State<(Arc<AuthState>, RouteAuthPolicy)>,
         req: Request,
         next: axum::middleware::Next| async move {
            auth_middleware(policy, auth_state, req, next).await
        },
    ))
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    // ── Configuration ────────────────────────────────────────────────────────
    let config_path = std::env::var("GILMORE_CONFIG").unwrap_or_else(|_| "gilmore.yaml".into());
    let cfg = GatewayConfig::from_file(&config_path).unwrap_or_else(|_| {
        info!("No config file found at {config_path}, using defaults");
        GatewayConfig::default()
    });

    // ── Observability ────────────────────────────────────────────────────────
    let (observability, _observability_guard) = observability::setup(cfg.observability.as_ref())?;

    // ── Upstream registry ────────────────────────────────────────────────────
    let registry = Arc::new(
        UpstreamRegistry::from_config(&cfg.upstreams)
            .context("failed to build upstream registry")?,
    );

    // ── Auth state ───────────────────────────────────────────────────────────
    let jwt_validator = cfg
        .auth
        .as_ref()
        .and_then(|a| a.jwt.as_ref())
        .map(JwtValidator::from_config)
        .transpose()
        .context("failed to build JWT validator")?
        .map(Arc::new);

    // Build the JWKS validator when an `auth.jwks` section is present.
    // This performs an OIDC discovery + initial key fetch at startup.
    let jwks_validator: Option<Arc<JwksValidator>> =
        if let Some(jwks_cfg) = cfg.auth.as_ref().and_then(|a| a.jwks.as_ref()) {
            info!(issuer_url = %jwks_cfg.issuer_url, "initialising JWKS validator");
            let v = JwksValidator::from_config(jwks_cfg)
                .await
                .context("failed to initialise JWKS validator")?;
            Some(Arc::new(v))
        } else {
            None
        };

    let auth_state = Arc::new(AuthState {
        jwt_validator,
        jwks_validator,
        external_http_validator: if let Some(ext_cfg) =
            cfg.auth.as_ref().and_then(|a| a.external_http.as_ref())
        {
            info!(url = %ext_cfg.url, "initialising external HTTP auth validator");
            let v = ExternalHttpValidator::from_config(ext_cfg)
                .context("failed to initialise external HTTP auth validator")?;
            Some(Arc::new(v))
        } else {
            None
        },
        external_grpc_validator: if let Some(grpc_cfg) =
            cfg.auth.as_ref().and_then(|a| a.external_grpc.as_ref())
        {
            info!(endpoint = %grpc_cfg.endpoint, "initialising external gRPC auth validator");
            let v = GrpcExternalValidator::connect(grpc_cfg)
                .await
                .context("failed to initialise external gRPC auth validator")?;
            Some(Arc::new(v))
        } else {
            None
        },
    });

    // ── Composition engine ───────────────────────────────────────────────────
    let composition_engine = Arc::new(CompositionEngine::new(Arc::clone(&registry)));

    // ── Federated engine (if any upstreams have openapi_url) ─────────────────
    let has_federated_upstreams = cfg.upstreams.values().any(|u| u.openapi_url.is_some());

    let federated_engine: Option<SharedFederatedEngine> = if has_federated_upstreams {
        info!("federated mode: fetching OpenAPI specs from upstreams");
        match FederatedEngine::from_config(&cfg.upstreams).await {
            Ok(engine) => {
                let route_count = engine.routes().len();
                info!(routes = route_count, "federated engine ready");
                Some(Arc::new(engine))
            }
            Err(e) => {
                tracing::error!(error = %e, "failed to initialise federated engine");
                None
            }
        }
    } else {
        None
    };

    // ── Router ───────────────────────────────────────────────────────────────
    let mut app = Router::new().route("/health", get(middleware::health_handler));

    if let Some(metrics_path) = observability.metrics_path(cfg.observability.as_ref())
        && let Some(metrics) = observability.metrics()
    {
        app = app.route(
            &metrics_path,
            get(observability::metrics_handler).with_state(metrics),
        );
    }

    // Register explicit routes from configuration
    for route in &cfg.routes {
        let policy = route.auth.clone().unwrap_or_default();

        if let Some(upstream_name) = &route.upstream {
            // Simple proxy route
            let proxy_state = ProxyState {
                registry: Arc::clone(&registry),
                upstream_name: upstream_name.clone(),
            };

            let handler = axum::routing::any(proxy_handler).with_state(proxy_state);

            let sub_router = if route.path.ends_with("{*path}") {
                let base = route.path.trim_end_matches("{*path}").trim_end_matches('/');
                Router::new()
                    .route(&route.path, handler.clone())
                    .route(base, handler.clone())
                    .route(&format!("{base}/"), handler)
            } else {
                Router::new().route(&route.path, handler)
            };

            app = app.merge(with_auth(sub_router, policy, Arc::clone(&auth_state)));
        } else if let Some(comp_config) = &route.composition {
            // Composition route
            let comp_state = CompositionState {
                engine: Arc::clone(&composition_engine),
                route_config: Arc::new(comp_config.clone()),
            };

            let handler = axum::routing::any(composition_handler).with_state(comp_state);
            let sub_router = Router::new().route(&route.path, handler);

            app = app.merge(with_auth(sub_router, policy, Arc::clone(&auth_state)));
        }
    }

    // Register federated catch-all (lower priority than explicit routes)
    if let Some(engine) = federated_engine {
        let fed_state = FederatedState { engine };
        let fed_policy = cfg
            .federated
            .as_ref()
            .and_then(|f| f.auth.clone())
            .unwrap_or_default();

        let prefix = cfg
            .federated
            .as_ref()
            .map(|f| f.path_prefix.trim_end_matches('/').to_string())
            .unwrap_or_default();

        let handler = get(federated_handler).with_state(fed_state);

        // Mount at <prefix>/{*path} to catch everything under the prefix
        let catch_all_path = if prefix.is_empty() {
            "/{*path}".to_string()
        } else {
            format!("{prefix}/{{*path}}")
        };

        let fed_router = Router::new().route(&catch_all_path, handler);
        app = app.merge(with_auth(fed_router, fed_policy, Arc::clone(&auth_state)));

        info!(path = %catch_all_path, "federated catch-all route registered");
    }

    // ── Global middleware stack ──────────────────────────────────────────────
    let app = app
        .layer(from_fn_with_state(
            (),
            |_: State<()>, req: Request, next: axum::middleware::Next| async move {
                next.run(req).await
            },
        ))
        .layer(axum::middleware::from_fn(middleware::request_id_middleware))
        .layer(axum::middleware::from_fn(
            middleware::request_logging_middleware,
        ))
        .layer(
            TraceLayer::new_for_http().make_span_with(|req: &Request<Body>| {
                let span = tracing::span!(
                    Level::INFO,
                    "http_request",
                    method = %req.method(),
                    route = %req.uri().path()
                );
                observability::attach_remote_parent(&span, req.headers());
                span
            }),
        );

    let app = if let Some(metrics) = observability.metrics() {
        app.layer(from_fn_with_state(
            metrics,
            observability::metrics_middleware,
        ))
    } else {
        app
    };

    // ── Start server ─────────────────────────────────────────────────────────
    let listener = tokio::net::TcpListener::bind(&cfg.listen)
        .await
        .context(format!("failed to bind to {}", cfg.listen))?;

    info!("gilmore gateway listening on {}", cfg.listen);
    axum::serve(listener, app).await.context("server error")?;

    Ok(())
}
