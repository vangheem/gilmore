use thiserror::Error;

#[derive(Debug, Error)]
pub enum GilmoreError {
    #[error("authentication error: {0}")]
    Auth(#[from] crate::auth::AuthError),

    #[error("proxy error: {0}")]
    Proxy(#[from] crate::proxy::ProxyError),

    #[error("composition error: {0}")]
    Composition(#[from] crate::composition::CompositionError),

    #[error("configuration error: {0}")]
    Config(String),

    #[error("upstream error: status={status}, body={body}")]
    Upstream { status: u16, body: String },

    #[error(transparent)]
    Internal(#[from] anyhow::Error),
}

pub type Result<T> = std::result::Result<T, GilmoreError>;
