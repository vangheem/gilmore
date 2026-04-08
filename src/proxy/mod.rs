use thiserror::Error;

#[derive(Debug, Error)]
pub enum ProxyError {
    #[error("upstream '{0}' not found in configuration")]
    UpstreamNotFound(String),

    #[error("request to upstream failed: {0}")]
    RequestFailed(String),

    #[error("upstream returned error status {status}: {body}")]
    UpstreamError { status: u16, body: String },

    #[error("request timeout")]
    Timeout,
}

pub mod handler;
pub mod upstream;

pub use handler::ProxyState;
pub use handler::proxy_handler;
pub use upstream::UpstreamRegistry;
