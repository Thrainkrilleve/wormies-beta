//! Map access from membership of one Discord server.
//!
//! The guild and the role come from the environment, so the repository never holds a
//! real server id. A manager turns the grant on per map. `/link` in that server hands
//! the member a one-time page. Confirming it while signed in links the account and
//! grants the role on each of their characters, on every map that opted in. A grant
//! somebody set by hand is left as it is. Unlinking removes only the derived rows.
//!
//! Membership is checked again with the bot token when a linked user signs in and every
//! hour. Somebody Discord says is no longer in the server, or who lacks the role
//! `DISCORD_ACCESS_ROLE_ID` names, loses the derived grants. An error or an outage says
//! nothing about membership, so it keeps them.

use std::time::Duration;

use serde::Deserialize;
use sqlx::PgPool;

use super::interactions::{CommandData, Interaction};
use crate::app::AppState;
use crate::config::{DiscordConfig, DiscordMapAccess};

const SOURCE: &str = "discord";

/// How often the derived grants are checked against the server.
const EVERY: Duration = Duration::from_hours(1);
/// Space between members in a sweep, to stay well inside Discord's rate limit.
const PACE: Duration = Duration::from_millis(250);
const CHECK_TIMEOUT: Duration = Duration::from_secs(10);

/// Discord's "Unknown Member" and "Unknown User" error codes: definitely not in the server.
const UNKNOWN_MEMBER: u64 = 10007;
const UNKNOWN_USER: u64 = 10013;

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
    if let Some(discord_user_id) = super::link::unlink(&state.db, user_id).await {
        super::nickname::clear_later(state, user_id, discord_user_id);
    }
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

/// The maps a Discord link grants access to, by name.
pub async fn enabled_maps(pool: &PgPool) -> Result<Vec<(i64, String)>, String> {
    sqlx::query_as(
        "select id, name from maps
         where discord_member_access and parent_id is null
         order by name, id",
    )
    .fetch_all(pool)
    .await
    .map_err(|err| err.to_string())
}

pub async fn is_enabled(pool: &PgPool, map_id: i64) -> Result<bool, String> {
    sqlx::query_scalar("select discord_member_access from maps where id = map_root($1)")
        .bind(map_id)
        .fetch_one(pool)
        .await
        .map_err(|err| err.to_string())
}

/// What Discord said about one user's place in the configured server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Membership {
    /// In the server, holding the required role if there is one.
    Member,
    /// Not in the server.
    NotMember,
    /// In the server, without the required role.
    MissingRole,
    /// No answer worth acting on: an outage, a rate limit, a bad token. Grants stay.
    Unknown,
}

impl Membership {
    fn revokes(self) -> bool {
        matches!(self, Self::NotMember | Self::MissingRole)
    }
}

/// Discord's error body; only the code is read.
#[derive(Deserialize)]
struct ApiError {
    code: u64,
}

/// The part of a guild member the check reads.
#[derive(Deserialize)]
struct GuildMember {
    #[serde(default)]
    roles: Vec<String>,
}

/// Asks Discord, with the bot token, whether a user is in the configured server.
#[derive(Clone)]
pub struct MemberCheck {
    http: reqwest::Client,
    api: String,
    token: String,
    guild_id: String,
    required_role_id: Option<String>,
    nickname_sync: bool,
}

impl std::fmt::Debug for MemberCheck {
    // By hand, so the bot token stays out of logs.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MemberCheck")
            .field("api", &self.api)
            .field("guild_id", &self.guild_id)
            .field("required_role_id", &self.required_role_id)
            .field("nickname_sync", &self.nickname_sync)
            .finish_non_exhaustive()
    }
}

impl MemberCheck {
    /// `api` is Discord's API root; tests point it at a stub.
    pub fn new(
        api: impl Into<String>,
        token: impl Into<String>,
        access: &DiscordMapAccess,
    ) -> Self {
        Self {
            http: crate::user_agent::client(),
            api: api.into().trim_end_matches('/').to_string(),
            token: token.into(),
            guild_id: access.guild_id.clone(),
            required_role_id: access.required_role_id.clone(),
            nickname_sync: access.nickname_sync,
        }
    }

    /// The check for this instance, when map access and the bot token are both configured.
    pub fn from_config(config: &DiscordConfig) -> Option<Self> {
        let access = config.access.as_ref()?;
        let token = config.bot_token.as_deref()?;
        Some(Self::new(super::API, token, access))
    }

    pub async fn membership(&self, discord_user_id: &str) -> Membership {
        if !super::is_snowflake(discord_user_id) || !super::is_snowflake(&self.guild_id) {
            return Membership::Unknown;
        }
        let url = format!(
            "{}/guilds/{}/members/{discord_user_id}",
            self.api, self.guild_id
        );
        let response = self
            .http
            .get(&url)
            .timeout(CHECK_TIMEOUT)
            .header("authorization", format!("Bot {}", self.token))
            .send()
            .await;
        let response = match response {
            Ok(response) => response,
            Err(err) => {
                tracing::warn!("discord membership check: {err}");
                return Membership::Unknown;
            }
        };
        let status = response.status();
        if status == reqwest::StatusCode::NOT_FOUND {
            // A 404 also comes back when the bot is not in the guild ("Unknown Guild"),
            // which is a setup problem and says nothing about this member.
            return match response.json::<ApiError>().await {
                Ok(ApiError {
                    code: UNKNOWN_MEMBER | UNKNOWN_USER,
                })
                | Err(_) => Membership::NotMember,
                Ok(ApiError { code }) => {
                    tracing::warn!("discord membership check: not found, code {code}");
                    Membership::Unknown
                }
            };
        }
        if !status.is_success() {
            tracing::warn!("discord membership check: Discord answered {status}");
            return Membership::Unknown;
        }
        let member: GuildMember = match response.json().await {
            Ok(member) => member,
            Err(err) => {
                tracing::warn!("discord membership check: unreadable member: {err}");
                return Membership::Unknown;
            }
        };
        match &self.required_role_id {
            Some(role) if !member.roles.iter().any(|held| held == role) => Membership::MissingRole,
            _ => Membership::Member,
        }
    }
}

/// What became of a nickname change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NicknameChange {
    Updated,
    /// It already read that.
    Unchanged,
    /// Not in the server.
    Absent,
    /// Discord said no: the bot lacks Manage Nicknames, or the member is the owner or
    /// ranks above the bot.
    Denied,
    Failed,
}

/// The nickname part of a guild member.
#[derive(Deserialize)]
struct MemberNick {
    #[serde(default)]
    nick: Option<String>,
}

impl MemberCheck {
    /// Set a member's server nickname, `None` to clear it. Reads it first, so a nickname
    /// that already reads right costs no write, as in the Laravel build.
    pub async fn set_nickname(&self, discord_user_id: &str, nick: Option<&str>) -> NicknameChange {
        if !super::is_snowflake(discord_user_id) || !super::is_snowflake(&self.guild_id) {
            return NicknameChange::Failed;
        }
        let url = format!(
            "{}/guilds/{}/members/{discord_user_id}",
            self.api, self.guild_id
        );
        let auth = format!("Bot {}", self.token);
        let current = match self
            .http
            .get(&url)
            .timeout(CHECK_TIMEOUT)
            .header("authorization", &auth)
            .send()
            .await
        {
            Ok(response) => response,
            Err(err) => {
                tracing::warn!("discord nickname: {err}");
                return NicknameChange::Failed;
            }
        };
        match current.status().as_u16() {
            404 => return NicknameChange::Absent,
            401 | 403 => return NicknameChange::Denied,
            status if !(200..300).contains(&status) => return NicknameChange::Failed,
            _ => {}
        }
        let Ok(member) = current.json::<MemberNick>().await else {
            return NicknameChange::Failed;
        };
        if member.nick.as_deref().filter(|n| !n.is_empty()) == nick {
            return NicknameChange::Unchanged;
        }
        let updated = self
            .http
            .patch(&url)
            .timeout(CHECK_TIMEOUT)
            .header("authorization", &auth)
            .json(&serde_json::json!({ "nick": nick }))
            .send()
            .await;
        match updated.map(|r| r.status().as_u16()) {
            Ok(status) if (200..300).contains(&status) => NicknameChange::Updated,
            Ok(401 | 403) => NicknameChange::Denied,
            Ok(_) => NicknameChange::Failed,
            Err(err) => {
                tracing::warn!("discord nickname: {err}");
                NicknameChange::Failed
            }
        }
    }

    /// Whether this instance sets nicknames at all.
    pub fn syncs_nicknames(&self) -> bool {
        self.nickname_sync
    }
}

/// Check one user again, dropping their Discord-derived grants on a definite no.
/// A user with no linked Discord account, or no derived grants, is not asked about.
pub async fn recheck(
    pool: &PgPool,
    check: &MemberCheck,
    user_id: i64,
) -> Result<Membership, String> {
    let linked: Option<String> = sqlx::query_scalar(
        "select a.discord_user_id from discord_accounts a
         where a.user_id = $1
           and exists (
               select 1 from map_access ma
               join characters c on c.id = ma.subject_id
               where ma.grant_source = $2 and c.user_id = a.user_id
           )",
    )
    .bind(user_id)
    .bind(SOURCE)
    .fetch_optional(pool)
    .await
    .map_err(|err| err.to_string())?;
    let Some(discord_user_id) = linked else {
        return Ok(Membership::Unknown);
    };
    let membership = check.membership(&discord_user_id).await;
    if membership.revokes() {
        tracing::info!("discord access for user {user_id} removed: {membership:?}");
        drop_grants(pool, user_id).await;
    }
    Ok(membership)
}

/// Check every linked user who holds a Discord-derived grant.
pub async fn recheck_all(pool: &PgPool, check: &MemberCheck, pace: Duration) -> Result<(), String> {
    let users: Vec<i64> = sqlx::query_scalar(
        "select distinct c.user_id from map_access ma
         join characters c on c.id = ma.subject_id
         join discord_accounts a on a.user_id = c.user_id
         where ma.grant_source = $1
         order by c.user_id",
    )
    .bind(SOURCE)
    .fetch_all(pool)
    .await
    .map_err(|err| err.to_string())?;
    for (index, user_id) in users.into_iter().enumerate() {
        if index > 0 && !pace.is_zero() {
            tokio::time::sleep(pace).await;
        }
        if let Err(err) = recheck(pool, check, user_id).await {
            tracing::warn!("discord membership recheck for user {user_id}: {err}");
        }
    }
    Ok(())
}

/// The hourly sweep: membership, then nicknames. Nothing runs unless map access and the
/// bot token are configured.
pub fn start(pool: PgPool, config: Option<&DiscordConfig>) {
    let Some(config) = config else {
        return;
    };
    if config.access.is_none() {
        return;
    }
    let Some(check) = MemberCheck::from_config(config) else {
        tracing::warn!(
            "DISCORD_ACCESS_GUILD_ID is set without DISCORD_BOT_TOKEN: membership is never re-checked"
        );
        return;
    };
    crate::background::spawn_every("discord member sync", EVERY, move || {
        let pool = pool.clone();
        let check = check.clone();
        async move {
            let access = recheck_all(&pool, &check, PACE).await;
            let nicknames = super::nickname::sync_all(&pool, &check, PACE).await;
            access.and(nicknames)
        }
    });
}

/// Re-check a user who just signed in, without holding up the sign-in.
pub fn recheck_on_sign_in(state: &AppState, user_id: i64) {
    let Some(check) = state.discord.as_deref().and_then(MemberCheck::from_config) else {
        return;
    };
    let pool = state.db.clone();
    tokio::spawn(async move {
        if let Err(err) = recheck(&pool, &check, user_id).await {
            tracing::warn!("discord membership recheck at sign-in for user {user_id}: {err}");
        }
        // Signing in can change the preferred character, and with it the nickname.
        if let Err(err) = super::nickname::sync(&pool, &check, user_id).await {
            tracing::warn!("discord nickname at sign-in for user {user_id}: {err}");
        }
    });
}
