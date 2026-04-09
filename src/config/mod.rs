use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// Top-level gateway configuration, typically loaded from a YAML/TOML file.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct GatewayConfig {
    /// Address to listen on, e.g. "0.0.0.0:8080"
    pub listen: String,

    /// Upstream service definitions
    pub upstreams: HashMap<String, UpstreamConfig>,

    /// Route definitions (explicit proxy / composition routes)
    pub routes: Vec<RouteConfig>,

    /// Optional federated gateway configuration.
    /// When present, the gateway automatically discovers routes from upstream
    /// OpenAPI specs and handles cross-service schema merging and $ref resolution.
    pub federated: Option<FederatedGatewayConfig>,

    /// Auth configuration
    pub auth: Option<AuthConfig>,

    /// Observability settings
    pub observability: Option<ObservabilityConfig>,
}

impl Default for GatewayConfig {
    fn default() -> Self {
        Self {
            listen: "0.0.0.0:8080".to_string(),
            upstreams: HashMap::new(),
            routes: Vec::new(),
            federated: None,
            auth: None,
            observability: None,
        }
    }
}

/// A named upstream backend service.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct UpstreamConfig {
    /// Base URL of the upstream, e.g. "http://api-service:3000"
    pub url: String,

    /// Optional OpenAPI spec URL (e.g. "http://api-service:3000/openapi.json").
    /// When set, this upstream participates in federated schema resolution.
    pub openapi_url: Option<String>,

    /// Optional per-upstream timeout in milliseconds
    pub timeout_ms: Option<u64>,

    /// Optional connection pool size
    pub pool_size: Option<usize>,
}

/// Configuration for the federated OpenAPI gateway mode.
/// When present, the gateway fetches OpenAPI specs from all participating upstreams,
/// merges their schemas, and handles cross-service $ref resolution automatically.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct FederatedGatewayConfig {
    /// Path prefix to mount the federated routes under, e.g. "/api"
    #[serde(default = "default_federated_prefix")]
    pub path_prefix: String,

    /// Authentication policy for federated routes
    pub auth: Option<RouteAuthPolicy>,
}

fn default_federated_prefix() -> String {
    "".to_string()
}

/// Describes how an incoming request is matched and forwarded.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct RouteConfig {
    /// Human-readable name for this route
    pub name: String,

    /// HTTP method(s) to match, e.g. ["GET", "POST"]. Empty = match all.
    #[serde(default)]
    pub methods: Vec<String>,

    /// Path prefix to match, e.g. "/api/v1/users"
    pub path: String,

    /// Named upstream to forward to (references `upstreams` map key)
    pub upstream: Option<String>,

    /// Inline composition definition (mutually exclusive with `upstream`)
    pub composition: Option<CompositionRouteConfig>,

    /// Authentication policy for this route
    pub auth: Option<RouteAuthPolicy>,

    /// Middleware to apply, in order
    #[serde(default)]
    pub middleware: Vec<String>,
}

/// A composed route that fans out to multiple upstreams and merges results.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct CompositionRouteConfig {
    /// Ordered list of steps to execute
    pub steps: Vec<CompositionStep>,

    /// Strategy for merging step results
    pub merge_strategy: MergeStrategy,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct CompositionStep {
    pub name: String,
    pub upstream: String,
    pub path: String,

    /// If true, failure of this step is non-fatal
    #[serde(default)]
    pub optional: bool,
}

#[derive(Debug, Clone, Deserialize, Serialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum MergeStrategy {
    /// Merge all JSON object responses into a single object
    #[default]
    MergeObjects,
    /// Return results as an array keyed by step name
    Array,
    /// Use the result of the named step as the final response
    UseStep(String),
}

/// Auth configuration at the gateway level.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct AuthConfig {
    pub jwt: Option<JwtConfig>,
    pub oidc: Option<OidcConfig>,
    /// Validate tokens via an OAuth2/OIDC server's well-known JWKS endpoint.
    /// No shared secret is required — public keys are fetched and cached automatically.
    pub jwks: Option<JwksConfig>,
    /// Delegate auth decisions to an external HTTP provider.
    pub external_http: Option<ExternalHttpAuthConfig>,
    /// Delegate auth decisions to an external gRPC provider using bidirectional streaming.
    pub external_grpc: Option<ExternalGrpcAuthConfig>,
}

/// Configuration for an external HTTP auth provider.
///
/// The gateway POSTs `{ path, method, headers }` to `<url>/validate-request`
/// and expects `{ allowed, deny_reason?, context? }` back.  Any non-2xx
/// response is treated as a denial.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ExternalHttpAuthConfig {
    /// Base URL of the auth provider, e.g. "http://auth-service:4000".
    /// The gateway appends `/validate-request`.
    pub url: String,

    /// Request timeout in milliseconds.  Defaults to 5000.
    #[serde(default = "default_external_auth_timeout_ms")]
    pub timeout_ms: u64,
}

/// Configuration for an external gRPC auth provider.
///
/// The gateway connects to `<endpoint>` and opens a single long-lived
/// bidirectional `AuthProvider.ValidateStream` RPC.  Each incoming HTTP
/// request is serialised as a `StreamValidateRequest` sent on the shared
/// stream; the provider replies with a `StreamValidateResponse` matched
/// by `request_id`.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ExternalGrpcAuthConfig {
    /// gRPC endpoint, e.g. "http://auth-service:50051".
    pub endpoint: String,

    /// Request timeout in milliseconds.  Defaults to 5000.
    #[serde(default = "default_external_auth_timeout_ms")]
    pub timeout_ms: u64,
}

fn default_external_auth_timeout_ms() -> u64 {
    5000
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct JwtConfig {
    /// Secret key (HS256) or PEM-encoded public key (RS256/ES256)
    pub secret: String,
    pub algorithm: Option<String>,
    pub issuer: Option<String>,
    pub audience: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct OidcConfig {
    pub issuer_url: String,
    pub client_id: String,
    pub client_secret: String,
    pub redirect_uri: String,
}

/// Configuration for validating JWTs via an OAuth2/OIDC server's JWKS endpoint.
///
/// The gateway fetches `<issuer_url>/.well-known/openid-configuration` to discover
/// the `jwks_uri`, then retrieves public keys from that URI. Keys are cached and
/// refreshed automatically when an unknown `kid` is encountered.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct JwksConfig {
    /// Base URL of the OAuth2/OIDC issuer, e.g. "https://auth.example.com".
    /// The gateway appends `/.well-known/openid-configuration` to discover the JWKS URI.
    pub issuer_url: String,

    /// Expected `aud` claim value.  When set, tokens with a non-matching audience
    /// are rejected.
    pub audience: Option<String>,

    /// Expected `iss` claim value.  Defaults to `issuer_url` when omitted.
    pub issuer: Option<String>,

    /// How long (in seconds) to cache the JWKS before re-fetching.
    /// Defaults to 300 (5 minutes).
    #[serde(default = "default_jwks_cache_ttl")]
    pub cache_ttl_secs: u64,
}

fn default_jwks_cache_ttl() -> u64 {
    300
}

/// Per-route authentication policy.
#[derive(Debug, Clone, Deserialize, Serialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum RouteAuthPolicy {
    /// No authentication required
    #[default]
    None,
    /// Require a valid JWT bearer token
    RequireJwt,
    /// Require JWT with specific claims
    RequireClaims(HashMap<String, serde_json::Value>),
    /// Require OIDC session
    RequireOidc,
    /// Delegate the auth decision to the configured external HTTP auth provider
    RequireExternalHttp,
    /// Delegate the auth decision to the configured external gRPC auth provider
    RequireExternalGrpc,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ObservabilityConfig {
    pub log_level: Option<String>,
    pub log_format: Option<LogFormat>,
    pub metrics: Option<MetricsConfig>,
    pub tracing: Option<TracingConfig>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct MetricsConfig {
    #[serde(default = "default_metrics_enabled")]
    pub enabled: bool,
    #[serde(default = "default_metrics_path")]
    pub path: String,
}

fn default_metrics_enabled() -> bool {
    true
}

fn default_metrics_path() -> String {
    "/metrics".to_string()
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct TracingConfig {
    #[serde(default)]
    pub enabled: bool,
    pub service_name: Option<String>,
    pub otlp_endpoint: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum LogFormat {
    #[default]
    Pretty,
    Json,
}

impl GatewayConfig {
    /// Load configuration from a YAML file path.
    pub fn from_file(path: &str) -> crate::error::Result<Self> {
        let content = std::fs::read_to_string(path)
            .map_err(|e| crate::error::GilmoreError::Config(e.to_string()))?;
        serde_yaml::from_str(&content)
            .map_err(|e| crate::error::GilmoreError::Config(e.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_gateway_config() {
        let cfg = GatewayConfig::default();
        assert_eq!(cfg.listen, "0.0.0.0:8080");
        assert!(cfg.upstreams.is_empty());
        assert!(cfg.routes.is_empty());
        assert!(cfg.federated.is_none());
        assert!(cfg.auth.is_none());
    }

    #[test]
    fn gateway_config_from_yaml() {
        let yaml = r#"
listen: "127.0.0.1:9090"
upstreams:
  users:
    url: "http://localhost:3001"
    openapi_url: "http://localhost:3001/openapi.json"
    timeout_ms: 5000
routes:
  - name: health
    path: /health
    methods: ["GET"]
    upstream: users
observability:
  metrics:
    enabled: true
    path: /metrics
  tracing:
    enabled: true
    service_name: gilmore-test
    otlp_endpoint: http://localhost:4318/v1/traces
"#;
        let cfg: GatewayConfig = serde_yaml::from_str(yaml).unwrap();
        assert_eq!(cfg.listen, "127.0.0.1:9090");
        assert!(cfg.upstreams.contains_key("users"));
        let users_upstream = &cfg.upstreams["users"];
        assert_eq!(users_upstream.url, "http://localhost:3001");
        assert_eq!(
            users_upstream.openapi_url.as_deref(),
            Some("http://localhost:3001/openapi.json")
        );
        assert_eq!(users_upstream.timeout_ms, Some(5000));
        assert_eq!(cfg.routes.len(), 1);
        assert_eq!(cfg.routes[0].name, "health");
        assert_eq!(cfg.routes[0].path, "/health");
        let observability = cfg
            .observability
            .expect("observability config should exist");
        let metrics = observability.metrics.expect("metrics config should exist");
        assert!(metrics.enabled);
        assert_eq!(metrics.path, "/metrics");
        let tracing = observability.tracing.expect("tracing config should exist");
        assert!(tracing.enabled);
        assert_eq!(tracing.service_name.as_deref(), Some("gilmore-test"));
    }

    #[test]
    fn upstream_config_optional_fields_default_to_none() {
        let yaml = r#"url: "http://example.com""#;
        let cfg: UpstreamConfig = serde_yaml::from_str(yaml).unwrap();
        assert_eq!(cfg.url, "http://example.com");
        assert!(cfg.openapi_url.is_none());
        assert!(cfg.timeout_ms.is_none());
        assert!(cfg.pool_size.is_none());
    }

    #[test]
    fn merge_strategy_defaults_to_merge_objects() {
        let strategy = MergeStrategy::default();
        assert!(matches!(strategy, MergeStrategy::MergeObjects));
    }

    #[test]
    fn merge_strategy_serde_round_trip() {
        let strategies = vec![
            (MergeStrategy::MergeObjects, "merge_objects"),
            (MergeStrategy::Array, "array"),
        ];
        for (strategy, expected_str) in strategies {
            let serialized = serde_yaml::to_string(&strategy).unwrap();
            assert!(serialized.trim() == expected_str, "got: {serialized}");
        }
    }

    #[test]
    fn use_step_strategy_serde() {
        let yaml = r#"!use_step "my_step""#;
        let strategy: MergeStrategy = serde_yaml::from_str(yaml).unwrap();
        assert!(matches!(strategy, MergeStrategy::UseStep(ref s) if s == "my_step"));
    }

    #[test]
    fn route_auth_policy_defaults_to_none() {
        let policy = RouteAuthPolicy::default();
        assert!(matches!(policy, RouteAuthPolicy::None));
    }

    #[test]
    fn route_auth_policy_serde_require_jwt() {
        let yaml = "require_jwt";
        let policy: RouteAuthPolicy = serde_yaml::from_str(yaml).unwrap();
        assert!(matches!(policy, RouteAuthPolicy::RequireJwt));
    }

    #[test]
    fn federated_config_default_path_prefix() {
        let yaml = r#"{}"#;
        let cfg: FederatedGatewayConfig = serde_yaml::from_str(yaml).unwrap();
        assert_eq!(cfg.path_prefix, "");
    }

    #[test]
    fn jwks_config_default_cache_ttl() {
        let yaml = r#"
issuer_url: "https://auth.example.com"
"#;
        let cfg: JwksConfig = serde_yaml::from_str(yaml).unwrap();
        assert_eq!(cfg.cache_ttl_secs, 300);
    }

    #[test]
    fn observability_metrics_defaults() {
        let yaml = r#"{}"#;
        let cfg: MetricsConfig = serde_yaml::from_str(yaml).unwrap();
        assert!(cfg.enabled);
        assert_eq!(cfg.path, "/metrics");
    }

    #[test]
    fn observability_tracing_defaults() {
        let yaml = r#"{}"#;
        let cfg: TracingConfig = serde_yaml::from_str(yaml).unwrap();
        assert!(!cfg.enabled);
        assert!(cfg.service_name.is_none());
        assert!(cfg.otlp_endpoint.is_none());
    }

    #[test]
    fn composition_step_optional_defaults_to_false() {
        let yaml = r#"
name: step1
upstream: users
path: /users
"#;
        let step: CompositionStep = serde_yaml::from_str(yaml).unwrap();
        assert!(!step.optional);
        assert_eq!(step.name, "step1");
    }

    #[test]
    fn external_http_auth_config_defaults() {
        let yaml = r#"url: "http://auth-service:4000""#;
        let cfg: ExternalHttpAuthConfig = serde_yaml::from_str(yaml).unwrap();
        assert_eq!(cfg.url, "http://auth-service:4000");
        assert_eq!(cfg.timeout_ms, 5000);
    }

    #[test]
    fn external_grpc_auth_config_defaults() {
        let yaml = r#"endpoint: "http://auth-service:50051""#;
        let cfg: ExternalGrpcAuthConfig = serde_yaml::from_str(yaml).unwrap();
        assert_eq!(cfg.endpoint, "http://auth-service:50051");
        assert_eq!(cfg.timeout_ms, 5000);
    }

    #[test]
    fn route_auth_policy_serde_require_external_http() {
        let yaml = "require_external_http";
        let policy: RouteAuthPolicy = serde_yaml::from_str(yaml).unwrap();
        assert!(matches!(policy, RouteAuthPolicy::RequireExternalHttp));
    }

    #[test]
    fn route_auth_policy_serde_require_external_grpc() {
        let yaml = "require_external_grpc";
        let policy: RouteAuthPolicy = serde_yaml::from_str(yaml).unwrap();
        assert!(matches!(policy, RouteAuthPolicy::RequireExternalGrpc));
    }
}
