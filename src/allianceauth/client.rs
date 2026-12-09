//! Alliance Auth's OIDC authorization-code flow.
//!
//! Confidential client, PKCE S256. The access token is used once, for userinfo, and
//! dropped: Alliance Auth expires it in about a minute. The refresh token is what later
//! passes use, and it is rotated when the provider sends a new one.

use std::sync::Arc;

use serde::Deserialize;
use serde_json::Value;

use super::claims::{self, AaProfile, ClaimError};
use crate::config::AllianceAuthConfig;

/// OIDC refresh token plus the account it currently describes.
///
/// The access token is not here. It was already spent on userinfo.
#[derive(Clone)]
pub struct SessionTokens {
    pub refresh_token: String,
    pub profile: AaProfile,
}

impl std::fmt::Debug for SessionTokens {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SessionTokens")
            .field("profile", &self.profile)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ClientError {
    #[error("Alliance Auth refused the refresh token")]
    RefreshRejected,
    #[error("Alliance Auth did not return a refresh token")]
    NoRefreshToken,
    #[error(transparent)]
    Claims(#[from] ClaimError),
    #[error("{0}")]
    Message(String),
}

#[derive(Clone)]
pub struct Client {
    http: reqwest::Client,
    pub config: Arc<AllianceAuthConfig>,
    authorization_endpoint: String,
    token_endpoint: String,
    userinfo_endpoint: String,
}

impl std::fmt::Debug for Client {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Client")
            .field("base_url", &self.config.base_url)
            .field("authorization_endpoint", &self.authorization_endpoint)
            .field("token_endpoint", &self.token_endpoint)
            .field("userinfo_endpoint", &self.userinfo_endpoint)
            .finish_non_exhaustive()
    }
}

impl Client {
    /// Read the discovery document (Alliance Auth's `{base}/o/.well-known/openid-configuration`
    /// unless `AA_DISCOVERY_URL` names another provider's) and keep those endpoints.
    pub async fn discover(
        http: reqwest::Client,
        config: AllianceAuthConfig,
    ) -> Result<Self, ClientError> {
        let url = config.discovery_url.clone();
        let response = http
            .get(&url)
            .send()
            .await
            .map_err(|err| ClientError::Message(format!("discovery failed: {err}")))?;
        let status = response.status();
        if !status.is_success() {
            return Err(ClientError::Message(format!("discovery returned {status}")));
        }
        let doc: Discovery = response
            .json()
            .await
            .map_err(|err| ClientError::Message(format!("discovery was not json: {err}")))?;
        let userinfo = doc
            .userinfo
            .unwrap_or_else(|| format!("{}/o/userinfo/", config.base_url.trim_end_matches('/')));
        Ok(Self::from_endpoints(
            http,
            config,
            doc.authorization,
            doc.token,
            userinfo,
        ))
    }

    pub fn from_endpoints(
        http: reqwest::Client,
        config: AllianceAuthConfig,
        authorization_endpoint: String,
        token_endpoint: String,
        userinfo_endpoint: String,
    ) -> Self {
        Self {
            http,
            config: Arc::new(config),
            authorization_endpoint,
            token_endpoint,
            userinfo_endpoint,
        }
    }

    /// Where the browser goes to sign in. The verifier stays on the server.
    pub fn authorize_url(&self, state: &str, verifier: &str) -> String {
        let challenge = code_challenge(verifier);
        // Some providers (Sovrel) require a nonce. The ID token isn't used here, so it is
        // only sent, not checked.
        let nonce = uuid::Uuid::new_v4().simple().to_string();
        let params = [
            ("response_type", "code"),
            ("client_id", self.config.client_id.as_str()),
            ("redirect_uri", self.config.redirect_uri.as_str()),
            ("scope", self.config.scopes.as_str()),
            ("state", state),
            ("code_challenge", challenge.as_str()),
            ("code_challenge_method", "S256"),
            ("nonce", nonce.as_str()),
        ];
        reqwest::Url::parse_with_params(&self.authorization_endpoint, params)
            .expect("authorization endpoint is a valid url")
            .to_string()
    }

    /// Trade the authorization code for a refresh token and the account it names.
    pub async fn exchange(&self, code: &str, verifier: &str) -> Result<SessionTokens, ClientError> {
        let token = self
            .token(&[
                ("grant_type", "authorization_code"),
                ("code", code),
                ("redirect_uri", self.config.redirect_uri.as_str()),
                ("code_verifier", verifier),
            ])
            .await?;
        let profile = self.userinfo(&token.access_token).await?;
        let refresh_token = token.refresh_token.ok_or(ClientError::NoRefreshToken)?;
        Ok(SessionTokens {
            refresh_token,
            profile,
        })
    }

    /// A new access token, spent immediately on userinfo, and the refresh token to keep.
    ///
    /// When the provider rotates, the returned token is the new one. When it does not,
    /// the previous token is kept. The access token is not returned.
    pub async fn refresh(&self, refresh_token: &str) -> Result<SessionTokens, ClientError> {
        let token = self
            .token(&[
                ("grant_type", "refresh_token"),
                ("refresh_token", refresh_token),
            ])
            .await?;
        let profile = self.userinfo(&token.access_token).await?;
        Ok(SessionTokens {
            refresh_token: token
                .refresh_token
                .unwrap_or_else(|| refresh_token.to_string()),
            profile,
        })
    }

    async fn token(&self, form: &[(&str, &str)]) -> Result<TokenResponse, ClientError> {
        let response = self
            .http
            .post(&self.token_endpoint)
            .basic_auth(&self.config.client_id, Some(&self.config.client_secret))
            .form(&form)
            .send()
            .await
            .map_err(|err| ClientError::Message(format!("token endpoint failed: {err}")))?;
        let status = response.status();
        let body = response.text().await.unwrap_or_default();
        if !status.is_success() {
            if is_invalid_grant(status, &body) {
                return Err(ClientError::RefreshRejected);
            }
            return Err(ClientError::Message(safe_oauth_error(status, &body)));
        }
        serde_json::from_str(&body)
            .map_err(|err| ClientError::Message(format!("token response was not json: {err}")))
    }

    async fn userinfo(&self, access_token: &str) -> Result<AaProfile, ClientError> {
        let response = self
            .http
            .get(&self.userinfo_endpoint)
            .bearer_auth(access_token)
            .send()
            .await
            .map_err(|err| ClientError::Message(format!("userinfo failed: {err}")))?;
        let status = response.status();
        if !status.is_success() {
            return Err(ClientError::Message(format!("userinfo returned {status}")));
        }
        let document: Value = response
            .json()
            .await
            .map_err(|err| ClientError::Message(format!("userinfo was not json: {err}")))?;
        Ok(claims::parse(&document, &self.config)?)
    }
}

#[derive(Debug, Deserialize)]
struct Discovery {
    #[serde(rename = "authorization_endpoint")]
    authorization: String,
    #[serde(rename = "token_endpoint")]
    token: String,
    #[serde(rename = "userinfo_endpoint")]
    userinfo: Option<String>,
}

#[derive(Debug, Deserialize)]
struct TokenResponse {
    access_token: String,
    #[serde(default)]
    refresh_token: Option<String>,
}

/// 43-128 unreserved characters. Two UUIDs, hex, are 64.
pub(super) fn verifier() -> String {
    format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    )
}

fn code_challenge(verifier: &str) -> String {
    use sha2::{Digest, Sha256};
    base64url(&Sha256::digest(verifier.as_bytes()))
}

fn base64url(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::new();
    let mut index = 0;
    while index + 3 <= bytes.len() {
        let n = (u32::from(bytes[index]) << 16)
            | (u32::from(bytes[index + 1]) << 8)
            | u32::from(bytes[index + 2]);
        push_digit(&mut out, TABLE, (n >> 18) & 63);
        push_digit(&mut out, TABLE, (n >> 12) & 63);
        push_digit(&mut out, TABLE, (n >> 6) & 63);
        push_digit(&mut out, TABLE, n & 63);
        index += 3;
    }
    if index < bytes.len() {
        let first = u32::from(bytes[index]);
        let second = bytes.get(index + 1).copied().map_or(0, u32::from);
        let n = (first << 16) | (second << 8);
        push_digit(&mut out, TABLE, (n >> 18) & 63);
        push_digit(&mut out, TABLE, (n >> 12) & 63);
        if index + 1 < bytes.len() {
            push_digit(&mut out, TABLE, (n >> 6) & 63);
        }
    }
    out
}

fn push_digit(out: &mut String, table: &[u8; 64], index: u32) {
    let index = usize::try_from(index).expect("a base64 digit index fits in usize");
    out.push(char::from(table[index]));
}

fn is_invalid_grant(status: reqwest::StatusCode, body: &str) -> bool {
    #[derive(Deserialize)]
    struct OAuthError {
        error: String,
    }
    status == reqwest::StatusCode::BAD_REQUEST
        && serde_json::from_str::<OAuthError>(body).is_ok_and(|err| err.error == "invalid_grant")
}

/// Status and the OAuth `error` code. The rest of the body can echo a token.
fn safe_oauth_error(status: reqwest::StatusCode, body: &str) -> String {
    #[derive(Deserialize)]
    struct OAuthError {
        error: String,
    }
    match serde_json::from_str::<OAuthError>(body) {
        Ok(err)
            if err.error.len() <= 40
                && err
                    .error
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_') =>
        {
            format!("token endpoint {status}: {}", err.error)
        }
        _ => format!("token endpoint {status}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::response::IntoResponse;

    /// RFC 7636 appendix B.
    #[test]
    fn pkce_s256_matches_the_spec_vector() {
        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        assert_eq!(
            code_challenge(verifier),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
    }

    #[test]
    fn the_authorize_url_carries_the_challenge_and_not_the_verifier() {
        let client = sample("http://127.0.0.1:9");
        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        let url = client.authorize_url("state-1", verifier);
        assert!(url.contains("code_challenge_method=S256"), "{url}");
        assert!(
            url.contains("code_challenge=E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"),
            "{url}"
        );
        assert!(!url.contains(verifier), "{url}");
        assert!(url.contains("redirect_uri="), "{url}");
        assert!(url.contains("nonce="), "{url}");
    }

    #[tokio::test]
    async fn exchange_keeps_the_refresh_token_and_drops_the_access_token() {
        let base = serve(|req: axum::http::Request<axum::body::Body>| async move {
            let path = req.uri().path().to_string();
            let body = axum::body::to_bytes(req.into_body(), 64 * 1024)
                .await
                .unwrap_or_default();
            let text = String::from_utf8_lossy(&body);
            if path.ends_with("/token") {
                assert!(text.contains("code_verifier=verifier-1"), "{text}");
                assert!(text.contains("grant_type=authorization_code"), "{text}");
                return axum::Json(serde_json::json!({
                    "access_token": "short-lived-access",
                    "refresh_token": "oidc-refresh",
                    "expires_in": 60,
                    "token_type": "Bearer"
                }))
                .into_response();
            }
            axum::Json(serde_json::json!({
                "sub": "9",
                "character_id": 1001,
                "character_name": "Main",
                "permissions": ["wormholesystems.access_wormholesystems"]
            }))
            .into_response()
        })
        .await;
        let client = sample(&base);
        let session = client.exchange("code-1", "verifier-1").await.unwrap();
        let rendered = format!("{session:?}");
        assert_eq!(session.refresh_token, "oidc-refresh");
        assert_eq!(session.profile.user_id, "9");
        assert!(!rendered.contains("short-lived-access"), "{rendered}");
    }

    #[tokio::test]
    async fn refresh_uses_the_new_token_when_the_provider_rotates() {
        let base = serve(|req: axum::http::Request<axum::body::Body>| async move {
            let path = req.uri().path().to_string();
            if path.ends_with("/token") {
                return axum::Json(serde_json::json!({
                    "access_token": "short-lived-access",
                    "refresh_token": "rotated",
                    "expires_in": 60
                }))
                .into_response();
            }
            axum::Json(serde_json::json!({
                "sub": "9",
                "character_id": 1001,
                "character_name": "Main"
            }))
            .into_response()
        })
        .await;
        let session = sample(&base).refresh("previous").await.unwrap();
        assert_eq!(session.refresh_token, "rotated");
        assert!(!format!("{session:?}").contains("short-lived-access"));
    }

    #[tokio::test]
    async fn a_dead_refresh_token_is_its_own_error() {
        let base = serve(|_req: axum::http::Request<axum::body::Body>| async move {
            (
                axum::http::StatusCode::BAD_REQUEST,
                r#"{"error":"invalid_grant"}"#,
            )
                .into_response()
        })
        .await;
        let err = sample(&base).refresh("previous").await.unwrap_err();
        assert!(matches!(err, ClientError::RefreshRejected), "{err}");
    }

    fn sample(base: &str) -> Client {
        let config = AllianceAuthConfig::parse(crate::config::AllianceAuthEnv {
            base_url: Some("https://auth.example.com".into()),
            client_id: Some("client".into()),
            client_secret: Some("secret".into()),
            public_url: Some("http://localhost".into()),
            ..crate::config::AllianceAuthEnv::default()
        })
        .unwrap()
        .unwrap();
        Client::from_endpoints(
            reqwest::Client::new(),
            config,
            format!("{base}/authorize"),
            format!("{base}/token"),
            format!("{base}/userinfo"),
        )
    }

    async fn serve<F, Fut>(handler: F) -> String
    where
        F: Fn(axum::http::Request<axum::body::Body>) -> Fut + Clone + Send + Sync + 'static,
        Fut: std::future::Future<Output = axum::response::Response> + Send + 'static,
    {
        use axum::Router;
        use axum::routing::{get, post};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let app = Router::new()
            .route("/token", post(handler.clone()))
            .route("/userinfo", get(handler));
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        format!("http://{addr}")
    }

    use crate::config::AllianceAuthConfig;
}
