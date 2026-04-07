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
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ObservabilityConfig {
    pub log_level: Option<String>,
    pub log_format: Option<LogFormat>,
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
