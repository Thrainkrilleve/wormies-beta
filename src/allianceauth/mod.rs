//! Alliance Auth sign-in.
//!
//! Off unless `AA_BASE_URL`, `AA_CLIENT_ID` and `AA_CLIENT_SECRET` are all set. EVE SSO
//! is unchanged when they are not. See `docs/allianceauth.md`.

mod account;
mod broker;
mod claims;
mod client;
mod login;
mod refresh;

pub use account::{LinkedCharacter, store_membership, upsert_account};
pub use broker::TokenBroker;
pub use claims::{AaProfile, parse};
pub use client::Client;
pub use login::begin;
pub(crate) use login::callback;
pub use refresh::start as start_refresh;

use std::sync::Arc;

pub(crate) use login::start as start_login;

use crate::config::AllianceAuthConfig;

/// Build the OIDC client and the ESI token broker from configuration already validated.
pub async fn connect(
    http: reqwest::Client,
    config: AllianceAuthConfig,
) -> Result<(Arc<Client>, Arc<TokenBroker>), client::ClientError> {
    let client = Client::discover(http.clone(), config).await?;
    let broker = Arc::new(TokenBroker::new(
        http,
        client.config.token_broker_url.clone(),
        client.config.client_id.clone(),
        client.config.client_secret.clone(),
    ));
    Ok((Arc::new(client), broker))
}
