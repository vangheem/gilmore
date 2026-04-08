use super::CompositionError;
use crate::{
    config::{CompositionRouteConfig, CompositionStep},
    observability,
    proxy::UpstreamRegistry,
};
use futures::future::join_all;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::Arc;
use tracing::{debug, warn};

/// Result of a single composition step.
#[derive(Debug)]
pub struct StepResult {
    pub name: String,
    pub body: Value,
}

/// Executes a composed route: fan-out to multiple upstreams, then merge.
#[derive(Clone)]
pub struct CompositionEngine {
    registry: Arc<UpstreamRegistry>,
}

impl CompositionEngine {
    pub fn new(registry: Arc<UpstreamRegistry>) -> Self {
        Self { registry }
    }

    /// Run all steps (potentially in parallel) and merge according to strategy.
    pub async fn execute(
        &self,
        config: &CompositionRouteConfig,
        request_headers: &HashMap<String, String>,
    ) -> Result<Value, CompositionError> {
        let futures: Vec<_> = config
            .steps
            .iter()
            .map(|step| self.run_step(step, request_headers))
            .collect();

        let results = join_all(futures).await;

        let mut step_results: Vec<StepResult> = Vec::new();

        for (step, result) in config.steps.iter().zip(results) {
            match result {
                Ok(body) => {
                    debug!(step = %step.name, "step succeeded");
                    step_results.push(StepResult {
                        name: step.name.clone(),
                        body,
                    });
                }
                Err(err) if step.optional => {
                    warn!(step = %step.name, error = %err, "optional step failed, continuing");
                }
                Err(err) => return Err(err),
            }
        }

        super::merger::merge(step_results, &config.merge_strategy)
    }

    async fn run_step(
        &self,
        step: &CompositionStep,
        headers: &HashMap<String, String>,
    ) -> Result<Value, CompositionError> {
        let upstream = self
            .registry
            .get(&step.upstream)
            .map_err(|_| CompositionError::UpstreamNotFound(step.upstream.clone()))?;

        let url = upstream.url_for(&step.path);

        let mut req = upstream.client.get(&url);
        for (k, v) in headers {
            req = req.header(k.as_str(), v.as_str());
        }

        let mut trace_headers = reqwest::header::HeaderMap::new();
        observability::inject_trace_context_reqwest(&mut trace_headers);
        req = req.headers(trace_headers);

        let resp = req
            .send()
            .await
            .map_err(|e| CompositionError::StepFailed(step.name.clone(), e.to_string()))?;

        let status = resp.status();
        let body: Value = resp
            .json()
            .await
            .map_err(|e| CompositionError::StepFailed(step.name.clone(), e.to_string()))?;

        if !status.is_success() {
            return Err(CompositionError::StepFailed(
                step.name.clone(),
                format!("upstream returned {status}"),
            ));
        }

        Ok(body)
    }
}
