use super::{AuthError, JwtValidator};
use crate::config::RouteAuthPolicy;
use axum::{
    body::Body,
    extract::Request,
    http::{header, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
    Json,
};
use serde_json::json;
use std::sync::Arc;

/// Shared auth state injected into the middleware.
#[derive(Clone)]
pub struct AuthState {
    pub jwt_validator: Option<Arc<JwtValidator>>,
}

/// Axum middleware that enforces a [`RouteAuthPolicy`].
pub async fn auth_middleware(
    policy: RouteAuthPolicy,
    state: Arc<AuthState>,
    req: Request,
    next: Next,
) -> Response {
    match enforce_policy(&policy, &state, &req) {
        Ok(()) => next.run(req).await,
        Err(err) => auth_error_response(err),
    }
}

fn enforce_policy(
    policy: &RouteAuthPolicy,
    state: &AuthState,
    req: &Request<Body>,
) -> Result<(), AuthError> {
    match policy {
        RouteAuthPolicy::None => Ok(()),

        RouteAuthPolicy::RequireJwt | RouteAuthPolicy::RequireClaims(_) => {
            let validator = state
                .jwt_validator
                .as_ref()
                .ok_or_else(|| AuthError::TokenValidation("JWT not configured".to_string()))?;

            let header_val = req
                .headers()
                .get(header::AUTHORIZATION)
                .and_then(|v| v.to_str().ok())
                .ok_or(AuthError::MissingHeader)?;

            let token = JwtValidator::extract_bearer(header_val)?;
            let claims = validator.validate(token)?;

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

            Ok(())
        }

        RouteAuthPolicy::RequireOidc => {
            // Placeholder: full OIDC session check would inspect a session cookie/token
            Err(AuthError::Oidc("OIDC session validation not yet implemented".to_string()))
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
    };

    (
        status,
        Json(json!({ "error": code, "message": err.to_string() })),
    )
        .into_response()
}

/// Tower layer wrapper so the middleware can be composed with axum routers.
#[derive(Clone)]
pub struct AuthLayer {
    pub state: Arc<AuthState>,
    pub policy: RouteAuthPolicy,
}
