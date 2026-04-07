use super::AuthError;
use crate::config::JwtConfig;
use jsonwebtoken::{decode, Algorithm, DecodingKey, Validation};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// Standard + custom JWT claims.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Claims {
    pub sub: String,
    pub iss: Option<String>,
    pub aud: Option<serde_json::Value>,
    pub exp: Option<u64>,
    pub iat: Option<u64>,

    /// Any additional custom claims from the token
    #[serde(flatten)]
    pub extra: HashMap<String, serde_json::Value>,
}

#[derive(Clone)]
pub struct JwtValidator {
    decoding_key: DecodingKey,
    validation: Validation,
}

impl JwtValidator {
    pub fn from_config(cfg: &JwtConfig) -> Result<Self, AuthError> {
        let algorithm = cfg
            .algorithm
            .as_deref()
            .unwrap_or("HS256")
            .parse::<Algorithm>()
            .map_err(|e| AuthError::TokenValidation(e.to_string()))?;

        let decoding_key = match algorithm {
            Algorithm::HS256 | Algorithm::HS384 | Algorithm::HS512 => {
                DecodingKey::from_secret(cfg.secret.as_bytes())
            }
            _ => DecodingKey::from_rsa_pem(cfg.secret.as_bytes())
                .map_err(|e| AuthError::TokenValidation(e.to_string()))?,
        };

        let mut validation = Validation::new(algorithm);

        if let Some(iss) = &cfg.issuer {
            validation.set_issuer(&[iss]);
        }

        if let Some(aud) = &cfg.audience {
            validation.set_audience(&[aud]);
        }

        Ok(Self {
            decoding_key,
            validation,
        })
    }

    /// Validate a raw bearer token string and return the decoded claims.
    pub fn validate(&self, token: &str) -> Result<Claims, AuthError> {
        decode::<Claims>(token, &self.decoding_key, &self.validation)
            .map(|data| data.claims)
            .map_err(|e| AuthError::TokenValidation(e.to_string()))
    }

    /// Extract the bearer token from an Authorization header value.
    pub fn extract_bearer(header_value: &str) -> Result<&str, AuthError> {
        header_value
            .strip_prefix("Bearer ")
            .ok_or(AuthError::InvalidTokenFormat)
    }
}
