use thiserror::Error;

#[derive(Debug, Error)]
pub enum CompositionError {
    #[error("step '{0}' failed: {1}")]
    StepFailed(String, String),

    #[error("merge failed: {0}")]
    MergeFailed(String),

    #[error("upstream '{0}' not found")]
    UpstreamNotFound(String),
}

pub mod engine;
pub mod merger;

pub use engine::CompositionEngine;
