use super::AuthError;

/// Placeholder for OIDC discovery and token exchange.
/// A full implementation would use the `openidconnect` crate.
pub struct OidcClient {
    pub issuer_url: String,
    pub client_id: String,
}

impl OidcClient {
    pub fn new(issuer_url: String, client_id: String) -> Self {
        Self {
            issuer_url,
            client_id,
        }
    }

    /// Returns the authorization redirect URL.
    pub fn authorization_url(&self, redirect_uri: &str, state: &str) -> Result<String, AuthError> {
        Ok(format!(
            "{}/authorize?response_type=code&client_id={}&redirect_uri={}&state={}",
            self.issuer_url, self.client_id, redirect_uri, state
        ))
    }

    /// Exchange an authorization code for tokens (stub).
    pub async fn exchange_code(&self, _code: &str) -> Result<String, AuthError> {
        Err(AuthError::Oidc(
            "OIDC token exchange not yet implemented".to_string(),
        ))
    }
}
