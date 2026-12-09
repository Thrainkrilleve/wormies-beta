//! Short-lived ESI access tokens, borrowed from Alliance Auth.
//!
//! `POST {AA_BASE_URL}/wormholesystems/api/character-token/` with HTTP Basic (the OIDC
//! client id and secret) and `{"character_id": N}`. The reply is an access token only.
//! A refresh token in that reply is ignored, and nothing is written to `esi_tokens`.

use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use futures_util::future::BoxFuture;
use serde::Deserialize;

use crate::esi::token_cache::CharacterTokenSource;
use crate::esi::{EsiError, Result, Token};

#[derive(Clone)]
pub struct TokenBroker {
    http: reqwest::Client,
    url: String,
    client_id: String,
    client_secret: String,
    /// Characters Alliance Auth has answered `no_token` for, so each is logged once
    /// rather than on every poll. A character leaves it when a token comes back.
    missing: Arc<Mutex<HashSet<i64>>>,
}

impl std::fmt::Debug for TokenBroker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TokenBroker")
            .field("url", &self.url)
            .field("client_id", &self.client_id)
            .finish_non_exhaustive()
    }
}

impl TokenBroker {
    pub fn new(
        http: reqwest::Client,
        url: impl Into<String>,
        client_id: impl Into<String>,
        client_secret: impl Into<String>,
    ) -> Self {
        Self {
            http,
            url: url.into(),
            client_id: client_id.into(),
            client_secret: client_secret.into(),
            missing: Arc::default(),
        }
    }

    pub async fn fetch(&self, character_id: i64) -> Result<Token> {
        let response = self
            .http
            .post(&self.url)
            .basic_auth(&self.client_id, Some(&self.client_secret))
            .json(&serde_json::json!({ "character_id": character_id }))
            .send()
            .await?;
        let status = response.status();
        if status == reqwest::StatusCode::NOT_FOUND {
            // Without this the character just drops out of tracking, and nothing says why.
            if self
                .missing
                .lock()
                .expect("missing lock")
                .insert(character_id)
            {
                tracing::warn!(
                    character_id,
                    "Alliance Auth lends no ESI token for this character: its account needs                      the access_wormholesystems permission there and a token with the location                      scopes, or the pilot can sign in with EVE Online instead"
                );
            }
            return Err(EsiError::TokenRejected);
        }
        if !status.is_success() {
            return Err(EsiError::Auth(format!("character token broker {status}")));
        }
        let body: BrokerResponse = response.json().await?;
        if body.access_token.is_empty() {
            return Err(EsiError::Auth(
                "character token broker returned no access token".into(),
            ));
        }
        self.missing
            .lock()
            .expect("missing lock")
            .remove(&character_id);
        let expires_in = body.expires_in.unwrap_or(1200);
        Ok(Token {
            access_token: body.access_token,
            // The broker does not lend a refresh token. An empty one is never saved.
            refresh_token: String::new(),
            expires_at: SystemTime::now() + Duration::from_secs(expires_in),
            scopes: body.scopes.unwrap_or_default(),
        })
    }
}

impl CharacterTokenSource for TokenBroker {
    fn character_token(&self, character_id: i64) -> BoxFuture<'_, Result<Token>> {
        Box::pin(self.fetch(character_id))
    }
}

/// Fields we keep. `refresh_token`, when a proxy adds one, is not deserialized.
#[derive(Debug, Deserialize)]
struct BrokerResponse {
    access_token: String,
    #[serde(default)]
    expires_in: Option<u64>,
    #[serde(default)]
    scopes: Option<Vec<String>>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::Router;
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use axum::routing::post;

    #[tokio::test]
    async fn a_brokered_token_drops_any_refresh_token_in_the_reply() {
        let secret = "esi-refresh-do-not-store";
        let base = serve(
            StatusCode::OK,
            serde_json::json!({
                "character_id": 1001,
                "access_token": "esi-access",
                "expires_in": 900,
                "scopes": ["esi-location.read_online.v1"],
                "refresh_token": secret
            }),
        )
        .await;
        let broker = TokenBroker::new(
            reqwest::Client::new(),
            format!("{base}/wormholesystems/api/character-token/"),
            "client",
            "secret",
        );
        let token = broker.fetch(1001).await.unwrap();
        assert_eq!(token.access_token, "esi-access");
        assert_eq!(token.refresh_token, "");
        assert_eq!(token.scopes, vec!["esi-location.read_online.v1"]);
        assert!(!format!("{token:?}").contains(secret));
        assert!(token.has_scope(crate::esi::Scope::ReadOnline));
    }

    #[tokio::test]
    async fn unauthorized_and_missing_are_distinct() {
        let denied = serve(
            StatusCode::UNAUTHORIZED,
            serde_json::json!({"error": "unauthorized"}),
        )
        .await;
        let broker = TokenBroker::new(
            reqwest::Client::new(),
            format!("{denied}/wormholesystems/api/character-token/"),
            "client",
            "secret",
        );
        let err = broker.fetch(1001).await.unwrap_err();
        assert!(matches!(err, EsiError::Auth(_)), "{err}");

        let missing = serve(
            StatusCode::NOT_FOUND,
            serde_json::json!({"error": "no_token"}),
        )
        .await;
        let broker = TokenBroker::new(
            reqwest::Client::new(),
            format!("{missing}/wormholesystems/api/character-token/"),
            "client",
            "secret",
        );
        let err = broker.fetch(1001).await.unwrap_err();
        assert!(matches!(err, EsiError::TokenRejected), "{err}");
    }

    async fn serve(status: StatusCode, body: serde_json::Value) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let app = Router::new().route(
            "/wormholesystems/api/character-token/",
            post(move |req: Request<Body>| {
                let body = body.clone();
                async move {
                    let auth = req
                        .headers()
                        .get(axum::http::header::AUTHORIZATION)
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("");
                    assert!(auth.starts_with("Basic "), "{auth}");
                    (status, axum::Json(body))
                }
            }),
        );
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        format!("http://{addr}")
    }
}
