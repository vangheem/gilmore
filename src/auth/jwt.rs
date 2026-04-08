use super::AuthError;
use crate::config::JwtConfig;
use jsonwebtoken::{Algorithm, DecodingKey, Validation, decode};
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

#[cfg(test)]
mod tests {
    use super::*;
    use jsonwebtoken::{EncodingKey, Header, encode};

    const TEST_SECRET: &str = "test-secret-key-that-is-long-enough";

    fn make_token(claims: &Claims, secret: &str) -> String {
        encode(
            &Header::default(), // HS256
            claims,
            &EncodingKey::from_secret(secret.as_bytes()),
        )
        .expect("failed to encode test token")
    }

    fn default_claims() -> Claims {
        Claims {
            sub: "user-123".to_string(),
            iss: None,
            aud: None,
            // exp far in the future (year 2100)
            exp: Some(4102444800),
            iat: None,
            extra: HashMap::new(),
        }
    }

    fn test_validator() -> JwtValidator {
        let cfg = JwtConfig {
            secret: TEST_SECRET.to_string(),
            algorithm: Some("HS256".to_string()),
            issuer: None,
            audience: None,
        };
        JwtValidator::from_config(&cfg).unwrap()
    }

    // ── extract_bearer ────────────────────────────────────────────────────────

    #[test]
    fn extract_bearer_valid() {
        let result = JwtValidator::extract_bearer("Bearer my.token.here");
        assert_eq!(result.unwrap(), "my.token.here");
    }

    #[test]
    fn extract_bearer_missing_prefix_returns_error() {
        let result = JwtValidator::extract_bearer("Token my.token.here");
        assert!(matches!(result, Err(AuthError::InvalidTokenFormat)));
    }

    #[test]
    fn extract_bearer_empty_string_returns_error() {
        let result = JwtValidator::extract_bearer("");
        assert!(matches!(result, Err(AuthError::InvalidTokenFormat)));
    }

    #[test]
    fn extract_bearer_bearer_only_returns_empty_token() {
        // "Bearer " prefix is stripped, leaving an empty string — that's fine
        // for extract_bearer (validation happens later)
        let result = JwtValidator::extract_bearer("Bearer ");
        assert_eq!(result.unwrap(), "");
    }

    // ── validate ─────────────────────────────────────────────────────────────

    #[test]
    fn validate_valid_token() {
        let validator = test_validator();
        let claims = default_claims();
        let token = make_token(&claims, TEST_SECRET);

        let decoded = validator.validate(&token).unwrap();
        assert_eq!(decoded.sub, "user-123");
    }

    #[test]
    fn validate_wrong_secret_fails() {
        let validator = test_validator();
        let claims = default_claims();
        let token = make_token(&claims, "wrong-secret-key-that-is-long-enough");

        let result = validator.validate(&token);
        assert!(matches!(result, Err(AuthError::TokenValidation(_))));
    }

    #[test]
    fn validate_expired_token_fails() {
        let validator = test_validator();
        let claims = Claims {
            sub: "user-456".to_string(),
            iss: None,
            aud: None,
            exp: Some(1), // epoch second 1 — long expired
            iat: None,
            extra: HashMap::new(),
        };
        let token = make_token(&claims, TEST_SECRET);

        let result = validator.validate(&token);
        assert!(matches!(result, Err(AuthError::TokenValidation(_))));
    }

    #[test]
    fn validate_custom_extra_claims_are_preserved() {
        let validator = test_validator();
        let mut claims = default_claims();
        claims
            .extra
            .insert("role".to_string(), serde_json::json!("admin"));

        let token = make_token(&claims, TEST_SECRET);
        let decoded = validator.validate(&token).unwrap();

        assert_eq!(decoded.extra.get("role"), Some(&serde_json::json!("admin")));
    }

    #[test]
    fn validate_malformed_token_fails() {
        let validator = test_validator();
        let result = validator.validate("not.a.jwt");
        assert!(matches!(result, Err(AuthError::TokenValidation(_))));
    }

    #[test]
    fn validate_empty_string_fails() {
        let validator = test_validator();
        let result = validator.validate("");
        assert!(matches!(result, Err(AuthError::TokenValidation(_))));
    }

    #[test]
    fn from_config_invalid_algorithm_returns_error() {
        let cfg = JwtConfig {
            secret: TEST_SECRET.to_string(),
            algorithm: Some("INVALID_ALGO".to_string()),
            issuer: None,
            audience: None,
        };
        let result = JwtValidator::from_config(&cfg);
        assert!(matches!(result, Err(AuthError::TokenValidation(_))));
    }

    #[test]
    fn from_config_defaults_to_hs256() {
        let cfg = JwtConfig {
            secret: TEST_SECRET.to_string(),
            algorithm: None, // should default to HS256
            issuer: None,
            audience: None,
        };
        let validator = JwtValidator::from_config(&cfg).unwrap();
        // Verify it can validate an HS256 token
        let claims = default_claims();
        let token = make_token(&claims, TEST_SECRET);
        assert!(validator.validate(&token).is_ok());
    }

    #[test]
    fn validate_with_issuer_constraint() {
        let cfg = JwtConfig {
            secret: TEST_SECRET.to_string(),
            algorithm: Some("HS256".to_string()),
            issuer: Some("my-issuer".to_string()),
            audience: None,
        };
        let validator = JwtValidator::from_config(&cfg).unwrap();

        // Token with matching issuer should pass
        let mut claims = default_claims();
        claims.iss = Some("my-issuer".to_string());
        let token = make_token(&claims, TEST_SECRET);
        assert!(validator.validate(&token).is_ok());

        // Token with wrong issuer should fail
        let mut claims_bad = default_claims();
        claims_bad.iss = Some("other-issuer".to_string());
        let token_bad = make_token(&claims_bad, TEST_SECRET);
        assert!(matches!(
            validator.validate(&token_bad),
            Err(AuthError::TokenValidation(_))
        ));
    }
}
