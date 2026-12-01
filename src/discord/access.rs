//! Map access from membership of one Discord server.
//!
//! The guild and the role come from the environment, so the repository never holds a
//! real server id. A manager turns the grant on per map. `/link` in that server hands
//! the member a one-time page. Confirming it while signed in links the account and
//! grants the role on each of their characters, on every map that opted in. A grant
//! somebody set by hand is left as it is. Unlinking removes only the derived rows.

use sqlx::PgPool;

use super::interactions::{CommandData, Interaction};
use crate::app::AppState;
use crate::config::DiscordMapAccess;

const SOURCE: &str = "discord";

/// Whether a manager wants members of the configured server to receive a role.
#[derive(Debug, Clone, Copy)]
pub enum MemberAccess {
    Off,
    On,
}

pub fn command_definitions() -> [serde_json::Value; 2] {
    [
        serde_json::json!({
            "name": "link",
            "description": "Link this Discord user and grant map access"
        }),
        serde_json::json!({
            "name": "unlink",
            "description": "Remove the link and the map access it granted"
        }),
    ]
}

/// `/link` and `/unlink`. These run before the "account must already be linked" check,
/// because linking is how an account becomes linked.
pub async fn reply(state: &AppState, interaction: &Interaction, data: &CommandData) -> String {
    match data.name.as_str() {
        "link" => link_reply(state, interaction).await,
        "unlink" => unlink_reply(state, interaction).await,
        _ => "That command is not one I know.".into(),
    }
}

async fn link_reply(state: &AppState, interaction: &Interaction) -> String {
    let Some(discord) = state.discord.as_ref() else {
        return "Discord map access is not configured.".into();
    };
    let Some(access) = discord.access.as_ref() else {
        return "Discord map access is not configured.".into();
    };
    let Some(guild) = interaction.guild_id.as_deref() else {
        return "Use /link in the server, not in a direct message.".into();
    };
    if guild != access.guild_id {
        return "This server does not grant map access.".into();
    }
    let Some(sender) = interaction.sender() else {
        return "I could not tell who you are.".into();
    };
    match issue_code(&state.db, &sender.id, &sender.username, guild).await {
        Ok(code) => format!(
            "Open this once while you are signed in. It expires in 15 minutes.\n{}/discord-access/link/{code}",
            discord.public_url
        ),
        Err(err) => {
            tracing::warn!("discord link code: {err}");
            "Could not start the link. Try again in a moment.".into()
        }
    }
}

async fn unlink_reply(state: &AppState, interaction: &Interaction) -> String {
    let Some(sender) = interaction.sender() else {
        return "I could not tell who you are.".into();
    };
    let Some(user_id) = super::user_for(&state.db, &sender.id).await else {
        return "This Discord user is not linked.".into();
    };
    super::link::unlink(&state.db, user_id).await;
    "Unlinked. Map access that came from Discord was removed. Grants set by hand were kept.".into()
}

pub async fn issue_code(
    pool: &PgPool,
    discord_user_id: &str,
    username: &str,
    guild_id: &str,
) -> Result<String, String> {
    let code = uuid::Uuid::new_v4().simple().to_string();
    sqlx::query(
        "insert into discord_link_codes (code, discord_user_id, username, guild_id, expires_at)
         values ($1, $2, $3, $4, now() + interval '15 minutes')",
    )
    .bind(&code)
    .bind(discord_user_id)
    .bind(username)
    .bind(guild_id)
    .execute(pool)
    .await
    .map_err(|err| err.to_string())?;
    Ok(code)
}

#[derive(Debug)]
pub enum ConfirmError {
    Unavailable,
    NotFound,
    Conflict,
    Failed(String),
}

/// How many character grants the confirmation wrote or refreshed.
pub async fn confirm(
    pool: &PgPool,
    user_id: i64,
    code: &str,
    access: Option<&DiscordMapAccess>,
) -> Result<u64, ConfirmError> {
    let Some(access) = access else {
        return Err(ConfirmError::Unavailable);
    };
    let row: Option<(String, String, String)> = sqlx::query_as(
        "select discord_user_id, username, guild_id
         from discord_link_codes
         where code = $1 and used_at is null and expires_at > now()",
    )
    .bind(code)
    .fetch_optional(pool)
    .await
    .map_err(|err| ConfirmError::Failed(err.to_string()))?;
    let Some((discord_user_id, username, guild_id)) = row else {
        return Err(ConfirmError::NotFound);
    };
    if guild_id != access.guild_id {
        return Err(ConfirmError::NotFound);
    }
    let holder: Option<i64> =
        sqlx::query_scalar("select user_id from discord_accounts where discord_user_id = $1")
            .bind(&discord_user_id)
            .fetch_optional(pool)
            .await
            .map_err(|err| ConfirmError::Failed(err.to_string()))?;
    if holder.is_some_and(|other| other != user_id) {
        return Err(ConfirmError::Conflict);
    }
    sqlx::query(
        "insert into discord_accounts (user_id, discord_user_id, username)
         values ($1, $2, $3)
         on conflict (user_id) do update set
             discord_user_id = excluded.discord_user_id,
             username = excluded.username,
             updated_at = now()",
    )
    .bind(user_id)
    .bind(&discord_user_id)
    .bind(&username)
    .execute(pool)
    .await
    .map_err(|err| ConfirmError::Failed(err.to_string()))?;
    sqlx::query("update discord_link_codes set used_at = now() where code = $1")
        .bind(code)
        .execute(pool)
        .await
        .map_err(|err| ConfirmError::Failed(err.to_string()))?;
    grant(pool, user_id, access.role.as_str()).await
}

async fn grant(pool: &PgPool, user_id: i64, role: &str) -> Result<u64, ConfirmError> {
    let written = sqlx::query(
        "insert into map_access (map_id, subject_type, subject_id, role, grant_source)
         select m.id, 'character', c.id, $2::map_role, $3
         from characters c
         join maps m on m.discord_member_access and m.parent_id is null
         where c.user_id = $1
         on conflict (map_id, subject_id) do update
             set role = excluded.role
             where map_access.grant_source = $3",
    )
    .bind(user_id)
    .bind(role)
    .bind(SOURCE)
    .execute(pool)
    .await
    .map_err(|err| ConfirmError::Failed(err.to_string()))?;
    Ok(written.rows_affected())
}

/// Drop grants that came from Discord. A row with no source was set by hand and stays.
pub async fn drop_grants(pool: &PgPool, user_id: i64) {
    let dropped = sqlx::query(
        "delete from map_access
         where grant_source = $2
           and subject_id in (select id from characters where user_id = $1)",
    )
    .bind(user_id)
    .bind(SOURCE)
    .execute(pool)
    .await;
    if let Err(err) = dropped {
        tracing::warn!("discord grant cleanup for user {user_id}: {err}");
    }
}

pub async fn set_enabled(pool: &PgPool, map_id: i64, switch: MemberAccess) -> Result<(), String> {
    sqlx::query("update maps set discord_member_access = $2 where id = map_root($1)")
        .bind(map_id)
        .bind(matches!(switch, MemberAccess::On))
        .execute(pool)
        .await
        .map_err(|err| err.to_string())?;
    Ok(())
}

pub async fn is_enabled(pool: &PgPool, map_id: i64) -> Result<bool, String> {
    sqlx::query_scalar("select discord_member_access from maps where id = map_root($1)")
        .bind(map_id)
        .fetch_one(pool)
        .await
        .map_err(|err| err.to_string())
}
