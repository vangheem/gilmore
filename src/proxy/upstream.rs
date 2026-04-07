use super::ProxyError;
use crate::config::UpstreamConfig;
use reqwest::Client;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

/// A registered upstream with its own HTTP client (respects per-upstream timeouts).
#[derive(Clone)]
pub struct Upstream {
    pub base_url: String,
    pub client: Client,
}

impl Upstream {
    pub fn from_config(cfg: &UpstreamConfig) -> Result<Self, ProxyError> {
        let timeout = Duration::from_millis(cfg.timeout_ms.unwrap_or(30_000));

        let client = Client::builder()
            .timeout(timeout)
            .build()
            .map_err(|e| ProxyError::RequestFailed(e.to_string()))?;

        Ok(Self {
            base_url: cfg.url.trim_end_matches('/').to_string(),
            client,
        })
    }

    /// Build the full URL for a given path.
    pub fn url_for(&self, path: &str) -> String {
        format!("{}{}", self.base_url, path)
    }
}

/// Thread-safe registry of all configured upstreams.
#[derive(Clone)]
pub struct UpstreamRegistry {
    inner: Arc<HashMap<String, Upstream>>,
}

impl UpstreamRegistry {
    pub fn from_config(configs: &HashMap<String, UpstreamConfig>) -> Result<Self, ProxyError> {
        let mut map = HashMap::with_capacity(configs.len());
        for (name, cfg) in configs {
            map.insert(name.clone(), Upstream::from_config(cfg)?);
        }
        Ok(Self {
            inner: Arc::new(map),
        })
    }

    pub fn get(&self, name: &str) -> Result<&Upstream, ProxyError> {
        self.inner
            .get(name)
            .ok_or_else(|| ProxyError::UpstreamNotFound(name.to_string()))
    }
}
