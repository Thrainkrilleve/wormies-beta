//! Linked members' server nicknames, set from their main character, as the Laravel build
//! did: `[ALLIANCE] [CORP] Name`, cut to Discord's 32 characters by shortening the name.
//!
//! The main character is the user's preferred one, or else their first by id. The bot sets
//! it when somebody links, when they sign in or pick another preferred character, and once
//! an hour for every linked account, so a corp or alliance move shows up on its own.
//! Unlinking clears it. `DISCORD_NICKNAME_SYNC=false` turns all of this off.
//!
//! Discord refuses to rename the server owner, or anyone ranked above the bot: that is
//! logged once per member and otherwise left alone.

use std::collections::HashSet;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use sqlx::PgPool;

use super::access::{MemberCheck, NicknameChange};
use crate::app::AppState;

/// Discord's limit on a server nickname, in characters.
pub const LIMIT: usize = 32;

/// `[ALLIANCE] [CORP] Name`, with a blank ticker left out. The tickers are kept whole and
/// the name is what gets shortened, so the nickname never says the wrong corp.
pub fn format(
    alliance_ticker: Option<&str>,
    corporation_ticker: Option<&str>,
    name: &str,
) -> String {
    let mut prefix = String::new();
    for ticker in [alliance_ticker, corporation_ticker]
        .into_iter()
        .flatten()
        .map(str::trim)
        .filter(|t| !t.is_empty())
    {
        prefix.push('[');
        prefix.push_str(ticker);
        prefix.push_str("] ");
    }
    let prefix_len = prefix.chars().count();
    if prefix_len > LIMIT {
        return prefix
            .chars()
            .take(LIMIT)
            .collect::<String>()
            .trim_end()
            .to_string();
    }
    let name: String = name.trim().chars().take(LIMIT - prefix_len).collect();
    format!("{prefix}{name}").trim_end().to_string()
}

/// The nickname `user_id` should carry: their preferred character, or their first.
pub async fn nickname_for(pool: &PgPool, user_id: i64) -> Result<Option<String>, sqlx::Error> {
    let main = sqlx::query!(
        r#"select c.name, co.ticker as "corporation_ticker?", al.ticker as "alliance_ticker?"
           from characters c
           left join corporations co on co.id = c.corporation_id
           left join alliances al on al.id = c.alliance_id
           where c.user_id = $1
           order by c.is_preferred desc, c.id
           limit 1"#,
        user_id,
    )
    .fetch_optional(pool)
    .await?;
    Ok(main.filter(|m| !m.name.trim().is_empty()).map(|m| {
        format(
            m.alliance_ticker.as_deref(),
            m.corporation_ticker.as_deref(),
            &m.name,
        )
    }))
}

/// Set `user_id`'s nickname, if they have linked Discord and this instance syncs them.
pub async fn sync(pool: &PgPool, check: &MemberCheck, user_id: i64) -> Result<(), sqlx::Error> {
    if !check.syncs_nicknames() {
        return Ok(());
    }
    let Some(discord_user_id) = super::account_for(pool, user_id)
        .await
        .map(|a| a.discord_user_id)
    else {
        return Ok(());
    };
    let Some(nick) = nickname_for(pool, user_id).await? else {
        return Ok(());
    };
    let change = check.set_nickname(&discord_user_id, Some(&nick)).await;
    note(user_id, change);
    Ok(())
}

/// Put back the member's own nickname, when they unlink.
pub async fn clear(check: &MemberCheck, user_id: i64, discord_user_id: &str) {
    if !check.syncs_nicknames() {
        return;
    }
    let change = check.set_nickname(discord_user_id, None).await;
    note(user_id, change);
}

/// Every linked account, one after another, `pace` apart.
pub async fn sync_all(pool: &PgPool, check: &MemberCheck, pace: Duration) -> Result<(), String> {
    if !check.syncs_nicknames() {
        return Ok(());
    }
    let users: Vec<i64> =
        sqlx::query_scalar!("select user_id from discord_accounts order by user_id")
            .fetch_all(pool)
            .await
            .map_err(|err| err.to_string())?;
    for (index, user_id) in users.into_iter().enumerate() {
        if index > 0 && !pace.is_zero() {
            tokio::time::sleep(pace).await;
        }
        if let Err(err) = sync(pool, check, user_id).await {
            tracing::warn!("discord nickname for user {user_id}: {err}");
        }
    }
    Ok(())
}

/// [`sync`] in the background, for a request that should not wait on Discord.
pub fn sync_later(state: &AppState, user_id: i64) {
    let Some(check) = state.discord.as_deref().and_then(MemberCheck::from_config) else {
        return;
    };
    let pool = state.db.clone();
    tokio::spawn(async move {
        if let Err(err) = sync(&pool, &check, user_id).await {
            tracing::warn!("discord nickname for user {user_id}: {err}");
        }
    });
}

/// [`clear`] in the background. Takes the Discord id, since the link is gone by the time
/// this runs.
pub fn clear_later(state: &AppState, user_id: i64, discord_user_id: String) {
    let Some(check) = state.discord.as_deref().and_then(MemberCheck::from_config) else {
        return;
    };
    tokio::spawn(async move { clear(&check, user_id, &discord_user_id).await });
}

/// A refusal is said once per member for the life of the process; it will not change until
/// somebody changes the server's roles.
fn note(user_id: i64, change: NicknameChange) {
    static SAID: OnceLock<Mutex<HashSet<i64>>> = OnceLock::new();
    match change {
        NicknameChange::Denied => {
            let first = SAID
                .get_or_init(Default::default)
                .lock()
                .expect("nickname log lock")
                .insert(user_id);
            if first {
                tracing::warn!(
                    "discord nickname for user {user_id}: Discord refused (the bot needs Manage Nicknames, and cannot rename the owner or anyone ranked above it)"
                );
            }
        }
        NicknameChange::Failed => tracing::warn!("discord nickname for user {user_id}: failed"),
        NicknameChange::Updated | NicknameChange::Unchanged | NicknameChange::Absent => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_tickers_then_the_name() {
        assert_eq!(
            format(Some("ALLY"), Some("CORP"), "Vursing"),
            "[ALLY] [CORP] Vursing"
        );
    }

    #[test]
    fn a_missing_ticker_is_left_out() {
        assert_eq!(format(None, Some("CORP"), "Vursing"), "[CORP] Vursing");
        assert_eq!(format(Some(" "), None, " Vursing "), "Vursing");
    }

    #[test]
    fn the_name_is_what_gets_shortened() {
        let nick = format(
            Some("ALLY"),
            Some("CORP"),
            "An Exceedingly Long Character Name",
        );
        assert_eq!(nick.chars().count(), LIMIT);
        assert!(nick.starts_with("[ALLY] [CORP] An Exceedingly"));
    }

    #[test]
    fn counts_characters_not_bytes() {
        let nick = format(None, None, &"é".repeat(40));
        assert_eq!(nick.chars().count(), LIMIT);
    }
}
