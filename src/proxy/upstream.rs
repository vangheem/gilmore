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

#[cfg(test)]
mod tests {
    use super::*;

    fn make_config(url: &str) -> UpstreamConfig {
        UpstreamConfig {
            url: url.to_string(),
            openapi_url: None,
            timeout_ms: None,
            pool_size: None,
        }
    }

    // ── Upstream::url_for ─────────────────────────────────────────────────────

    #[test]
    fn url_for_appends_path() {
        let cfg = make_config("http://localhost:3001");
        let upstream = Upstream::from_config(&cfg).unwrap();
        assert_eq!(upstream.url_for("/users"), "http://localhost:3001/users");
    }

    #[test]
    fn url_for_trims_trailing_slash_from_base() {
        let cfg = make_config("http://localhost:3001/");
        let upstream = Upstream::from_config(&cfg).unwrap();
        // Trailing slash on base_url is stripped at construction time
        assert_eq!(upstream.url_for("/users"), "http://localhost:3001/users");
    }

    #[test]
    fn url_for_with_path_params() {
        let cfg = make_config("http://api.example.com");
        let upstream = Upstream::from_config(&cfg).unwrap();
        assert_eq!(
            upstream.url_for("/users/42/reviews"),
            "http://api.example.com/users/42/reviews"
        );
    }

    #[test]
    fn url_for_empty_path() {
        let cfg = make_config("http://localhost:3001");
        let upstream = Upstream::from_config(&cfg).unwrap();
        assert_eq!(upstream.url_for(""), "http://localhost:3001");
    }

    // ── UpstreamRegistry ──────────────────────────────────────────────────────

    #[test]
    fn registry_get_existing_upstream() {
        let mut configs = HashMap::new();
        configs.insert("users".to_string(), make_config("http://localhost:3001"));
        let registry = UpstreamRegistry::from_config(&configs).unwrap();

        let upstream = registry.get("users").unwrap();
        assert_eq!(upstream.base_url, "http://localhost:3001");
    }

    #[test]
    fn registry_get_missing_upstream_returns_error() {
        let registry = UpstreamRegistry::from_config(&HashMap::new()).unwrap();
        let result = registry.get("nonexistent");
        assert!(matches!(result, Err(ProxyError::UpstreamNotFound(_))));
        if let Err(ProxyError::UpstreamNotFound(name)) = result {
            assert_eq!(name, "nonexistent");
        }
    }

    #[test]
    fn registry_from_config_multiple_upstreams() {
        let mut configs = HashMap::new();
        configs.insert("users".to_string(), make_config("http://localhost:3001"));
        configs.insert("products".to_string(), make_config("http://localhost:3002"));

        let registry = UpstreamRegistry::from_config(&configs).unwrap();
        assert!(registry.get("users").is_ok());
        assert!(registry.get("products").is_ok());
    }

    #[test]
    fn registry_from_empty_config() {
        let registry = UpstreamRegistry::from_config(&HashMap::new()).unwrap();
        assert!(registry.get("anything").is_err());
    }
}
