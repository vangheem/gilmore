use std::collections::HashMap;
use std::sync::Arc;

use axum::{
    Json,
    extract::Request,
    http::{StatusCode, header},
    middleware::Next,
    response::{IntoResponse, Response},
};
use serde_json::json;

use super::{AuthError, ExternalHttpValidator, GrpcExternalValidator, JwksValidator, JwtValidator};
use crate::config::RouteAuthPolicy;

// ---------------------------------------------------------------------------
// AuthState
// ---------------------------------------------------------------------------

/// Shared auth state injected into the middleware.
#[derive(Clone)]
pub struct AuthState {
    /// Validates tokens using a shared secret or PEM public key.
    pub jwt_validator: Option<Arc<JwtValidator>>,
    /// Validates tokens using public keys fetched from an OAuth2 JWKS endpoint.
    /// Takes precedence over `jwt_validator` when both are configured.
    pub jwks_validator: Option<Arc<JwksValidator>>,
    /// Delegates auth decisions to an external HTTP service.
    pub external_http_validator: Option<Arc<ExternalHttpValidator>>,
    /// Delegates auth decisions to an external gRPC service via a shared
    /// bidirectional stream.
    pub external_grpc_validator: Option<Arc<GrpcExternalValidator>>,
}

// ---------------------------------------------------------------------------
// Middleware
// ---------------------------------------------------------------------------

/// Axum middleware that enforces a [`RouteAuthPolicy`].
pub async fn auth_middleware(
    policy: RouteAuthPolicy,
    state: Arc<AuthState>,
    req: Request,
    next: Next,
) -> Response {
    // Extract the Authorization header value and request metadata before any
    // await points so we don't hold a reference to `req` across the async
    // boundary (Request<Body> is not Sync).
    let auth_header: Option<String> = req
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_owned());

    let path = req.uri().path().to_owned();
    let method = req.method().as_str().to_owned();

    // Collect headers as a plain HashMap for forwarding to external validators.
    let headers: HashMap<String, String> = req
        .headers()
        .iter()
        .filter_map(|(k, v)| v.to_str().ok().map(|s| (k.to_string(), s.to_owned())))
        .collect();

    match enforce_policy(&policy, &state, auth_header, &path, &method, &headers).await {
        Ok(ctx) => {
            // Inject any context the external provider returned as request
            // extension headers so upstream handlers / upstreams can read them.
            let mut req = req;
            for (k, v) in &ctx {
                let header_name = format!("x-auth-context-{}", k.to_lowercase());
                if let (Ok(name), Ok(value)) = (
                    header::HeaderName::from_bytes(header_name.as_bytes()),
                    header::HeaderValue::from_str(v),
                ) {
                    req.headers_mut().insert(name, value);
                }
            }
            next.run(req).await
        }
        Err(err) => auth_error_response(err),
    }
}

async fn enforce_policy(
    policy: &RouteAuthPolicy,
    state: &AuthState,
    auth_header: Option<String>,
    path: &str,
    method: &str,
    headers: &HashMap<String, String>,
) -> Result<HashMap<String, String>, AuthError> {
    match policy {
        RouteAuthPolicy::None => Ok(HashMap::new()),

        RouteAuthPolicy::RequireJwt | RouteAuthPolicy::RequireClaims(_) => {
            let header_val = auth_header.ok_or(AuthError::MissingHeader)?;
            let token = JwtValidator::extract_bearer(&header_val)?;

            // Prefer JWKS validator (no shared secret needed) when available.
            let claims = if let Some(jwks) = &state.jwks_validator {
                jwks.validate(token).await?
            } else if let Some(jwt) = &state.jwt_validator {
                jwt.validate(token)?
            } else {
                return Err(AuthError::TokenValidation(
                    "no JWT validator configured".to_string(),
                ));
            };

            if let RouteAuthPolicy::RequireClaims(required) = policy {
                for (key, expected) in required {
                    let actual = claims
                        .extra
                        .get(key)
                        .ok_or_else(|| AuthError::InsufficientClaims(key.clone()))?;
                    if actual != expected {
                        return Err(AuthError::InsufficientClaims(format!(
                            "{key}: expected {expected}, got {actual}"
                        )));
                    }
                }
            }

            Ok(HashMap::new())
        }

        RouteAuthPolicy::RequireOidc => {
            // Placeholder: full OIDC session check would inspect a session cookie/token
            Err(AuthError::Oidc(
                "OIDC session validation not yet implemented".to_string(),
            ))
        }

        RouteAuthPolicy::RequireExternalHttp => {
            let validator = state.external_http_validator.as_ref().ok_or_else(|| {
                AuthError::ExternalProvider(
                    "require_external_http policy set but no external_http auth provider configured"
                        .to_string(),
                )
            })?;
            validator.validate(path, method, headers).await
        }

        RouteAuthPolicy::RequireExternalGrpc => {
            let validator = state.external_grpc_validator.as_ref().ok_or_else(|| {
                AuthError::ExternalProvider(
                    "require_external_grpc policy set but no external_grpc auth provider configured"
                        .to_string(),
                )
            })?;
            validator.validate(path, method, headers).await
        }
    }
}

fn auth_error_response(err: AuthError) -> Response {
    let (status, code) = match &err {
        AuthError::MissingHeader | AuthError::InvalidTokenFormat => {
            (StatusCode::UNAUTHORIZED, "unauthorized")
        }
        AuthError::TokenValidation(_) => (StatusCode::UNAUTHORIZED, "invalid_token"),
        AuthError::InsufficientClaims(_) => (StatusCode::FORBIDDEN, "forbidden"),
        AuthError::Oidc(_) => (StatusCode::UNAUTHORIZED, "oidc_error"),
        AuthError::ExternalProvider(_) => (StatusCode::UNAUTHORIZED, "external_auth_denied"),
    };

    (
        status,
        Json(json!({ "error": code, "message": err.to_string() })),
    )
        .into_response()
}

// ---------------------------------------------------------------------------
// Tower layer wrapper
// ---------------------------------------------------------------------------

/// Tower layer wrapper so the middleware can be composed with axum routers.
#[derive(Clone)]
pub struct AuthLayer {
    pub state: Arc<AuthState>,
    pub policy: RouteAuthPolicy,
}
