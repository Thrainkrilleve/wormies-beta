//! Re-read group and state membership, the way affiliation refresh re-reads corporations.
//!
//! Each pass spends the stored OIDC refresh token on one userinfo call. The access token
//! from that call is not kept. A provider that rotates the refresh token is written back
//! before anything else, so a later failure cannot strand the account on a dead token.

use std::sync::Arc;

use sqlx::PgPool;

use super::account::{self, AccountError};
use super::client::{Client, ClientError};
use crate::esi::EsiClient;

pub fn start(pool: PgPool, client: Arc<Client>, esi: EsiClient) {
    let every = client.config.membership_refresh;
    crate::background::spawn_every("alliance auth membership", every, move || {
        let (pool, client, esi) = (pool.clone(), Arc::clone(&client), esi.clone());
        async move { refresh_all(&pool, &client, &esi).await }
    });
}

async fn refresh_all(pool: &PgPool, client: &Client, esi: &EsiClient) -> Result<(), sqlx::Error> {
    let rows = sqlx::query!("select user_id, refresh_token from aa_credentials")
        .fetch_all(pool)
        .await?;
    for row in rows {
        if let Err(err) = refresh_one(pool, client, esi, row.user_id, &row.refresh_token).await {
            tracing::warn!(user_id = row.user_id, "alliance auth membership: {err}");
        }
    }
    Ok(())
}

async fn refresh_one(
    pool: &PgPool,
    client: &Client,
    esi: &EsiClient,
    user_id: i64,
    refresh_token: &str,
) -> Result<(), RefreshError> {
    let session = match client.refresh(refresh_token).await {
        Ok(session) => session,
        Err(ClientError::RefreshRejected) => {
            return Err(RefreshError::Message(
                "refresh token was refused; the pilot has to sign in again".into(),
            ));
        }
        Err(err) => return Err(RefreshError::Message(err.to_string())),
    };
    sqlx::query!(
        "update aa_credentials set refresh_token = $2, updated_at = now() where user_id = $1",
        user_id,
        session.refresh_token,
    )
    .execute(pool)
    .await?;

    if !session.profile.admitted(&client.config) {
        account::suspend(pool, user_id).await?;
        tracing::info!(
            user_id,
            "alliance auth: permission gate failed, sessions ended"
        );
        return Ok(());
    }

    let characters = account::resolve(pool, esi, &session.profile).await;
    if characters.is_empty() {
        return Err(RefreshError::Message(
            "userinfo named no EVE character".into(),
        ));
    }
    // The user already exists. Linking by the same subject keeps the account; a subject
    // that moved to someone else is left for the next interactive login to sort out.
    account::upsert_account(
        pool,
        &session.profile,
        &characters,
        &session.refresh_token,
        Some(user_id),
    )
    .await?;
    Ok(())
}

#[derive(Debug, thiserror::Error)]
enum RefreshError {
    #[error(transparent)]
    Db(#[from] sqlx::Error),
    #[error(transparent)]
    Account(#[from] AccountError),
    #[error("{0}")]
    Message(String),
}
