//! JWKS-based JWT validation via OAuth2/OIDC well-known discovery.
//!
//! [`JwksValidator`] discovers public keys from an OAuth2 server without
//! requiring any shared secret:
//!
//! 1. Fetches `<issuer_url>/.well-known/openid-configuration`
//! 2. Extracts the `jwks_uri` from the discovery document
//! 3. Downloads the JSON Web Key Set and caches the keys in memory
//! 4. On each incoming JWT, matches the token's `kid` header to a cached key
//!    and validates the signature; if the `kid` is unknown the JWKS is
//!    re-fetched once (handles key rotation).
//!
//! Supported key types: RSA (`RS256`, `RS384`, `RS512`) and EC (`ES256`, `ES384`).

use super::AuthError;
use crate::{auth::jwt::Claims, config::JwksConfig};
use jsonwebtoken::{Algorithm, DecodingKey, Header, Validation, decode, decode_header};
use reqwest::Client;
use serde::Deserialize;
use std::{
    collections::HashMap,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::RwLock;
use tracing::{debug, info, warn};

// ---------------------------------------------------------------------------
// OIDC discovery + JWKS wire types
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
struct OidcDiscovery {
    jwks_uri: String,
    #[serde(default)]
    issuer: String,
}

#[derive(Debug, Deserialize)]
struct JwksResponse {
    keys: Vec<Jwk>,
}

/// A single JSON Web Key.
#[derive(Debug, Clone, Deserialize)]
pub struct Jwk {
    /// Key type: "RSA" | "EC"
    pub kty: String,
    /// Key ID (matches the `kid` field in JWT headers)
    pub kid: Option<String>,
    /// Algorithm hint, e.g. "RS256"
    pub alg: Option<String>,
    /// RSA modulus (base64url-encoded)
    pub n: Option<String>,
    /// RSA public exponent (base64url-encoded)
    pub e: Option<String>,
    /// EC curve, e.g. "P-256"
    pub crv: Option<String>,
    /// EC x coordinate (base64url-encoded)
    pub x: Option<String>,
    /// EC y coordinate (base64url-encoded)
    pub y: Option<String>,
}

// ---------------------------------------------------------------------------
// Key cache
// ---------------------------------------------------------------------------

struct KeyCache {
    /// kid → (DecodingKey, Algorithm)
    keys: HashMap<String, (DecodingKey, Algorithm)>,
    /// A fallback list for tokens that don't have a `kid` header; we try each
    /// key in order and succeed on the first valid signature.
    all_keys: Vec<(DecodingKey, Algorithm)>,
    fetched_at: Instant,
    ttl: Duration,
}

impl KeyCache {
    fn new(ttl: Duration) -> Self {
        Self {
            keys: HashMap::new(),
            all_keys: Vec::new(),
            fetched_at: Instant::now() - ttl, // force an initial fetch
            ttl,
        }
    }

    fn is_stale(&self) -> bool {
        self.fetched_at.elapsed() > self.ttl
    }

    fn populate(&mut self, jwks: &JwksResponse) {
        self.keys.clear();
        self.all_keys.clear();

        for jwk in &jwks.keys {
            let Some((dk, alg)) = decoding_key_from_jwk(jwk) else {
                warn!(kid = ?jwk.kid, kty = %jwk.kty, "skipping unsupported JWK");
                continue;
            };
            if let Some(kid) = &jwk.kid {
                self.keys.insert(kid.clone(), (dk.clone(), alg));
            }
            self.all_keys.push((dk, alg));
        }

        self.fetched_at = Instant::now();
        info!(key_count = self.all_keys.len(), "JWKS key cache refreshed");
    }
}

// ---------------------------------------------------------------------------
// JwksValidator
// ---------------------------------------------------------------------------

/// Validates JWTs using public keys fetched from an OAuth2/OIDC JWKS endpoint.
///
/// This is the zero-secret alternative to [`JwtValidator`]: no shared key
/// ever needs to leave the authorization server.
pub struct JwksValidator {
    http: Client,
    jwks_uri: Arc<String>,
    validation_template: Validation,
    cache: RwLock<KeyCache>,
}

impl JwksValidator {
    /// Build a validator from config by fetching the well-known discovery document.
    pub async fn from_config(cfg: &JwksConfig) -> Result<Self, AuthError> {
        let http = Client::builder()
            .timeout(Duration::from_secs(10))
            .build()
            .map_err(|e| AuthError::Oidc(format!("failed to build HTTP client: {e}")))?;

        // Fetch the OIDC discovery document.
        let discovery_url = format!(
            "{}/.well-known/openid-configuration",
            cfg.issuer_url.trim_end_matches('/')
        );
        debug!(url = %discovery_url, "fetching OIDC discovery document");

        let discovery: OidcDiscovery = http
            .get(&discovery_url)
            .send()
            .await
            .map_err(|e| AuthError::Oidc(format!("discovery fetch failed: {e}")))?
            .error_for_status()
            .map_err(|e| AuthError::Oidc(format!("discovery returned error status: {e}")))?
            .json()
            .await
            .map_err(|e| AuthError::Oidc(format!("failed to parse discovery document: {e}")))?;

        info!(jwks_uri = %discovery.jwks_uri, "OIDC discovery complete");

        // Build the Validation template.  We disable `exp` so that
        // per-call validation can still work if the user omits it, but
        // we do validate `iss` and `aud` when configured.
        let mut validation = Validation::new(Algorithm::RS256);
        // We will set the algorithm per-key at validation time; disable the
        // default RS256 requirement so we can override it.
        validation.algorithms = vec![
            Algorithm::RS256,
            Algorithm::RS384,
            Algorithm::RS512,
            Algorithm::ES256,
            Algorithm::ES384,
        ];

        let effective_issuer = cfg
            .issuer
            .clone()
            .unwrap_or_else(|| cfg.issuer_url.trim_end_matches('/').to_string());
        validation.set_issuer(&[&effective_issuer]);

        if let Some(aud) = &cfg.audience {
            validation.set_audience(&[aud]);
        } else {
            validation.validate_aud = false;
        }

        let ttl = Duration::from_secs(cfg.cache_ttl_secs);
        let cache = RwLock::new(KeyCache::new(ttl));

        let validator = Self {
            http,
            jwks_uri: Arc::new(discovery.jwks_uri),
            validation_template: validation,
            cache,
        };

        // Eagerly populate the cache so the first request is fast.
        validator.refresh_cache().await?;

        Ok(validator)
    }

    // -----------------------------------------------------------------------
    // Public API
    // -----------------------------------------------------------------------

    /// Validate a raw bearer token and return the decoded claims.
    pub async fn validate(&self, token: &str) -> Result<Claims, AuthError> {
        let header = decode_header(token)
            .map_err(|e| AuthError::TokenValidation(format!("invalid JWT header: {e}")))?;

        // First attempt using the cached keys.
        match self.try_validate(token, &header).await {
            Ok(claims) => Ok(claims),
            Err(AuthError::TokenValidation(ref msg)) if msg.contains("InvalidKeyId") => {
                // Unknown kid — attempt a cache refresh and retry once.
                debug!("unknown kid, refreshing JWKS cache");
                self.refresh_cache().await?;
                self.try_validate(token, &header).await
            }
            Err(e) => Err(e),
        }
    }

    /// Extract the bearer token from an `Authorization` header value.
    pub fn extract_bearer(header_value: &str) -> Result<&str, AuthError> {
        header_value
            .strip_prefix("Bearer ")
            .ok_or(AuthError::InvalidTokenFormat)
    }

    // -----------------------------------------------------------------------
    // Internal helpers
    // -----------------------------------------------------------------------

    async fn try_validate(&self, token: &str, header: &Header) -> Result<Claims, AuthError> {
        let cache = self.cache.read().await;

        // Proactively refresh if stale (best-effort; we don't block the
        // current request if the refresh fails, we just use stale keys).
        drop(cache);
        {
            let stale = self.cache.read().await.is_stale();
            if stale {
                let _ = self.refresh_cache().await;
            }
        }
        let cache = self.cache.read().await;

        if let Some(kid) = &header.kid {
            // We have a kid — look up the exact key.
            if let Some((dk, alg)) = cache.keys.get(kid) {
                return self.decode_with_key(token, dk, *alg);
            }
            // kid present but not in cache → signal for refresh
            return Err(AuthError::TokenValidation(
                "InvalidKeyId: kid not found in JWKS".to_string(),
            ));
        }

        // No kid — try every cached key.
        if cache.all_keys.is_empty() {
            return Err(AuthError::TokenValidation(
                "JWKS cache is empty".to_string(),
            ));
        }

        let mut last_err = AuthError::TokenValidation("no matching key found".to_string());
        for (dk, alg) in &cache.all_keys {
            match self.decode_with_key(token, dk, *alg) {
                Ok(claims) => return Ok(claims),
                Err(e) => last_err = e,
            }
        }
        Err(last_err)
    }

    fn decode_with_key(
        &self,
        token: &str,
        dk: &DecodingKey,
        alg: Algorithm,
    ) -> Result<Claims, AuthError> {
        let mut v = self.validation_template.clone();
        v.algorithms = vec![alg];
        decode::<Claims>(token, dk, &v)
            .map(|d| d.claims)
            .map_err(|e| AuthError::TokenValidation(e.to_string()))
    }

    async fn refresh_cache(&self) -> Result<(), AuthError> {
        debug!(jwks_uri = %self.jwks_uri, "fetching JWKS");
        let jwks: JwksResponse = self
            .http
            .get(self.jwks_uri.as_str())
            .send()
            .await
            .map_err(|e| AuthError::Oidc(format!("JWKS fetch failed: {e}")))?
            .error_for_status()
            .map_err(|e| AuthError::Oidc(format!("JWKS endpoint returned error: {e}")))?
            .json()
            .await
            .map_err(|e| AuthError::Oidc(format!("failed to parse JWKS: {e}")))?;

        let mut cache = self.cache.write().await;
        cache.populate(&jwks);
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// JWK → DecodingKey conversion
// ---------------------------------------------------------------------------

fn decoding_key_from_jwk(jwk: &Jwk) -> Option<(DecodingKey, Algorithm)> {
    match jwk.kty.as_str() {
        "RSA" => {
            let n = jwk.n.as_deref()?;
            let e = jwk.e.as_deref()?;
            let dk = DecodingKey::from_rsa_components(n, e).ok()?;
            let alg = rsa_algorithm(jwk.alg.as_deref());
            Some((dk, alg))
        }
        "EC" => {
            let crv = jwk.crv.as_deref()?;
            let x = jwk.x.as_deref()?;
            let y = jwk.y.as_deref()?;
            let (dk, alg) = ec_key_and_alg(crv, x, y)?;
            Some((dk, alg))
        }
        other => {
            debug!(kty = %other, "unsupported JWK key type");
            None
        }
    }
}

fn rsa_algorithm(alg_hint: Option<&str>) -> Algorithm {
    match alg_hint {
        Some("RS384") => Algorithm::RS384,
        Some("RS512") => Algorithm::RS512,
        _ => Algorithm::RS256, // default
    }
}

fn ec_key_and_alg(crv: &str, x: &str, y: &str) -> Option<(DecodingKey, Algorithm)> {
    match crv {
        "P-256" => {
            let dk = DecodingKey::from_ec_components(x, y).ok()?;
            Some((dk, Algorithm::ES256))
        }
        "P-384" => {
            let dk = DecodingKey::from_ec_components(x, y).ok()?;
            Some((dk, Algorithm::ES384))
        }
        other => {
            debug!(crv = %other, "unsupported EC curve");
            None
        }
    }
}
