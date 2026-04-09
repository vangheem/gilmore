use thiserror::Error;

#[derive(Debug, Error)]
pub enum AuthError {
    #[error("missing authorization header")]
    MissingHeader,

    #[error("invalid token format")]
    InvalidTokenFormat,

    #[error("token validation failed: {0}")]
    TokenValidation(String),

    #[error("insufficient claims: missing {0}")]
    InsufficientClaims(String),

    #[error("OIDC error: {0}")]
    Oidc(String),

    #[error("external auth provider error: {0}")]
    ExternalProvider(String),
}

pub mod external;
pub mod grpc;
pub mod jwks;
pub mod jwt;
pub mod middleware;
pub mod oidc;

pub use external::ExternalHttpValidator;
pub use grpc::GrpcExternalValidator;
pub use jwks::JwksValidator;
pub use jwt::JwtValidator;
pub use middleware::AuthState;
