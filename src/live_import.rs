//! `wormholesystems import-live`: bring users, characters, Discord links and maps over from
//! the Laravel app in one go, from the bundle its `wormies:export-beta` command writes.
//!
//! Nobody has to sign in again or run `/link` again:
//!
//! - Each live user becomes a user here with no Alliance Auth subject yet, holding the
//!   same EVE characters. Their first Alliance Auth login adopts that user instead of
//!   making a new one (see `allianceauth::account`), so the Discord link, the maps they
//!   own and their grants are already there.
//! - A live user whose characters already sit on a user here (somebody signed in to the
//!   beta first) is merged into that user. Characters it does not have yet are added.
//! - Each map goes through the ordinary map importer, so the bundle carries the same
//!   `wormholesystems-map-export` file a manager could download, plus the owner and the
//!   handful of settings that file leaves out.
//! - Discord membership access carries over for maps whose live server is the one this
//!   instance is configured for (`DISCORD_ACCESS_GUILD_ID`). The role is the one the live
//!   map used. A grant somebody set by hand is never overwritten.
//!
//! Running it twice is safe: `live_import_users` and `live_import_maps` remember what the
//! first run did, and a second run skips it. `--dry-run` checks the whole bundle and
//! reports what would happen without writing anything.

use std::collections::{HashMap, HashSet};

use serde::Deserialize;
use sqlx::PgPool;

use crate::maps::Actor;
use crate::maps::transfer::{ImportTarget, SectionSet, import_map_for_owner, parse_export};

pub const FORMAT: &str = "wormies-live-bundle";
pub const VERSION: i64 = 1;

const DISCORD_SOURCE: &str = "discord";
const ALL_SECTIONS: [&str; 6] = [
    "settings",
    "access",
    "solarsystems",
    "connections",
    "signatures",
    "routes",
];

/// Whether a run writes, or only reports what it would do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    DryRun,
    Write,
}

#[derive(Debug, Deserialize)]
pub struct Bundle {
    pub format: String,
    pub version: i64,
    #[serde(default)]
    pub users: Vec<LiveUser>,
    #[serde(default)]
    pub maps: Vec<LiveMap>,
}

#[derive(Debug, Deserialize)]
pub struct LiveUser {
    pub live_id: i64,
    #[serde(default)]
    pub characters: Vec<LiveCharacter>,
    pub discord: Option<LiveDiscordAccount>,
}

#[derive(Debug, Deserialize)]
pub struct LiveCharacter {
    pub id: i64,
    pub name: String,
    pub owner_hash: Option<String>,
    pub corporation: Option<LiveEntity>,
    pub alliance: Option<LiveEntity>,
    #[serde(default)]
    pub is_preferred: bool,
}

#[derive(Debug, Deserialize)]
pub struct LiveEntity {
    pub id: i64,
    pub name: String,
    pub ticker: String,
}

#[derive(Debug, Deserialize)]
pub struct LiveDiscordAccount {
    pub discord_user_id: String,
    pub username: String,
    pub display_name: Option<String>,
    pub avatar: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct LiveMap {
    pub live_id: i64,
    pub owner_character_id: Option<i64>,
    pub description: Option<String>,
    pub is_public: Option<bool>,
    pub ghost_unlinked_wormholes: Option<bool>,
    pub eve_scout_sync: Option<bool>,
    pub eve_scout_max_jumps: Option<i32>,
    pub discord: Option<LiveMapDiscord>,
    /// A `wormholesystems-map-export` file with every section.
    pub export: serde_json::Value,
}

#[derive(Debug, Deserialize)]
pub struct LiveMapDiscord {
    pub guild_id: Option<String>,
    pub status: String,
    /// `viewer` or `member`.
    pub permission: String,
    #[serde(default)]
    pub grants: Vec<LiveDiscordGrant>,
}

#[derive(Debug, Deserialize)]
pub struct LiveDiscordGrant {
    pub live_user_id: i64,
}

/// How a run went, one line per thing worth knowing. Printed by the CLI.
#[derive(Debug, Default)]
pub struct Report {
    pub users_created: u32,
    pub users_merged: u32,
    pub users_already_imported: u32,
    pub characters_added: u32,
    pub discord_links: u32,
    pub maps_imported: u32,
    pub maps_already_imported: u32,
    pub discord_maps: u32,
    pub discord_grants: u64,
    pub warnings: Vec<String>,
}

impl Report {
    pub fn lines(&self, mode: Mode) -> Vec<String> {
        let mut lines = vec![
            format!(
                "{}users: {} new, {} merged into an existing user, {} already imported",
                if mode == Mode::DryRun {
                    "(dry run) "
                } else {
                    ""
                },
                self.users_created,
                self.users_merged,
                self.users_already_imported
            ),
            format!(
                "characters added: {}, Discord links: {}",
                self.characters_added, self.discord_links
            ),
            format!(
                "maps: {} imported, {} already imported",
                self.maps_imported, self.maps_already_imported
            ),
            format!(
                "Discord member access: {} maps, {} character grants",
                self.discord_maps, self.discord_grants
            ),
        ];
        lines.extend(self.warnings.iter().map(|w| format!("warning: {w}")));
        lines
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ImportError {
    #[error("{0}")]
    Bundle(String),
    #[error(transparent)]
    Db(#[from] sqlx::Error),
}

/// Parse and check the bundle before anything is written. Every map's export is parsed
/// here too, so a bad map stops the run before the first user is created.
pub fn parse_bundle(content: &str) -> Result<Bundle, ImportError> {
    let bundle: Bundle = serde_json::from_str(content)
        .map_err(|err| ImportError::Bundle(format!("this is not a live bundle: {err}")))?;
    if bundle.format != FORMAT {
        return Err(ImportError::Bundle(format!(
            "expected format `{FORMAT}`, found `{}`",
            bundle.format
        )));
    }
    if bundle.version != VERSION {
        return Err(ImportError::Bundle(format!(
            "expected version {VERSION}, found {}",
            bundle.version
        )));
    }
    for map in &bundle.maps {
        parse_map(map)?;
    }
    Ok(bundle)
}

fn parse_map(map: &LiveMap) -> Result<crate::maps::transfer::ParsedExport, ImportError> {
    let sections = ALL_SECTIONS.map(String::from);
    let set = SectionSet::from_names(&sections).map_err(|e| ImportError::Bundle(e.to_string()))?;
    parse_export(&map.export.to_string(), set, ImportTarget::NewMap)
        .map_err(|err| ImportError::Bundle(format!("live map {}: {err}", map.live_id)))
}

/// Bring the bundle in. `guild_id` is this instance's `DISCORD_ACCESS_GUILD_ID`, if any.
/// With [`Mode::DryRun`] nothing is written; the report says what a real run would do as far as
/// it can tell without writing (maps whose owner would only exist after the users are
/// created are counted as imported).
pub async fn run(
    pool: &PgPool,
    bundle: &Bundle,
    guild_id: Option<&str>,
    mode: Mode,
) -> Result<Report, ImportError> {
    let dry_run = mode == Mode::DryRun;
    let mut report = Report::default();
    let mut users: HashMap<i64, i64> = HashMap::new();
    let mut planned_characters: HashMap<i64, i64> = HashMap::new();

    for live in &bundle.users {
        if live.characters.is_empty() {
            report.warnings.push(format!(
                "live user {} has no characters, skipped",
                live.live_id
            ));
            continue;
        }
        if dry_run {
            plan_user(pool, live, &mut report).await?;
            for c in &live.characters {
                planned_characters.insert(c.id, live.live_id);
            }
            continue;
        }
        let user_id = import_user(pool, live, &mut report).await?;
        users.insert(live.live_id, user_id);
    }

    for map in &bundle.maps {
        let done: Option<i64> =
            sqlx::query_scalar("select map_id from live_import_maps where live_map_id = $1")
                .bind(map.live_id)
                .fetch_optional(pool)
                .await?;
        if done.is_some() {
            report.maps_already_imported += 1;
            continue;
        }
        let Some(owner_character) = map.owner_character_id else {
            report
                .warnings
                .push(format!("live map {} has no owner, skipped", map.live_id));
            continue;
        };
        if dry_run {
            let owned: Option<i64> = sqlx::query_scalar(
                "select user_id from characters where id = $1 and user_id is not null",
            )
            .bind(owner_character)
            .fetch_optional(pool)
            .await?;
            if owned.is_none() && !planned_characters.contains_key(&owner_character) {
                report.warnings.push(format!(
                    "live map {}: owner character {owner_character} belongs to no user, would be skipped",
                    map.live_id
                ));
                continue;
            }
            report.maps_imported += 1;
            if discord_matches(map, guild_id)
                && let Some(discord) = &map.discord
            {
                report.discord_maps += 1;
                // One grant per character of each granted user, as the real run writes them.
                let granted: HashSet<i64> = discord.grants.iter().map(|g| g.live_user_id).collect();
                report.discord_grants += planned_characters
                    .values()
                    .filter(|live_user| granted.contains(live_user))
                    .count()
                    .try_into()
                    .unwrap_or(0);
            }
            continue;
        }
        import_one_map(pool, map, owner_character, &users, guild_id, &mut report).await?;
    }

    for map in &bundle.maps {
        if let Some(discord) = &map.discord
            && discord.status == "active"
            && !discord_matches(map, guild_id)
        {
            report.warnings.push(format!(
                "live map {}: Discord server {} is not this instance's DISCORD_ACCESS_GUILD_ID, its member access was not carried over",
                map.live_id,
                discord.guild_id.as_deref().unwrap_or("(none)")
            ));
        }
    }
    Ok(report)
}

fn discord_matches(map: &LiveMap, guild_id: Option<&str>) -> bool {
    match (&map.discord, guild_id) {
        (Some(discord), Some(guild)) => {
            discord.status == "active" && discord.guild_id.as_deref() == Some(guild)
        }
        _ => false,
    }
}

async fn plan_user(pool: &PgPool, live: &LiveUser, report: &mut Report) -> Result<(), ImportError> {
    let done: Option<i64> =
        sqlx::query_scalar("select user_id from live_import_users where live_user_id = $1")
            .bind(live.live_id)
            .fetch_optional(pool)
            .await?;
    if done.is_some() {
        report.users_already_imported += 1;
        return Ok(());
    }
    let ids: Vec<i64> = live.characters.iter().map(|c| c.id).collect();
    let existing: Option<i64> = sqlx::query_scalar(
        "select user_id from characters where id = any($1) and user_id is not null limit 1",
    )
    .bind(&ids)
    .fetch_optional(pool)
    .await?;
    if existing.is_some() {
        report.users_merged += 1;
    } else {
        report.users_created += 1;
    }
    // The real run adds every character that no user holds yet.
    let unowned: i64 = sqlx::query_scalar(
        "select count(*) from unnest($1::bigint[]) as incoming(id)
         where not exists (
             select 1 from characters c where c.id = incoming.id and c.user_id is not null
         )",
    )
    .bind(&ids)
    .fetch_one(pool)
    .await?;
    report.characters_added += u32::try_from(unowned).unwrap_or(0);
    if live.discord.is_some() {
        report.discord_links += 1;
    }
    Ok(())
}

async fn import_user(
    pool: &PgPool,
    live: &LiveUser,
    report: &mut Report,
) -> Result<i64, ImportError> {
    let mut tx = pool.begin().await?;
    let done: Option<i64> =
        sqlx::query_scalar("select user_id from live_import_users where live_user_id = $1")
            .bind(live.live_id)
            .fetch_optional(&mut *tx)
            .await?;
    if let Some(user_id) = done {
        report.users_already_imported += 1;
        tx.commit().await?;
        return Ok(user_id);
    }

    let ids: Vec<i64> = live.characters.iter().map(|c| c.id).collect();
    let existing: Option<i64> = sqlx::query_scalar(
        "select user_id from characters
         where id = any($1) and user_id is not null
         order by user_id limit 1",
    )
    .bind(&ids)
    .fetch_optional(&mut *tx)
    .await?;
    let user_id = if let Some(user_id) = existing {
        report.users_merged += 1;
        user_id
    } else {
        report.users_created += 1;
        sqlx::query_scalar("insert into users default values returning id")
            .fetch_one(&mut *tx)
            .await?
    };

    store_characters(&mut tx, user_id, live, report).await?;
    if let Some(discord) = &live.discord {
        link_discord(&mut tx, user_id, live.live_id, discord, report).await?;
    }

    sqlx::query("insert into live_import_users (live_user_id, user_id) values ($1, $2)")
        .bind(live.live_id)
        .bind(user_id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(user_id)
}

async fn store_characters(
    tx: &mut sqlx::PgConnection,
    user_id: i64,
    live: &LiveUser,
    report: &mut Report,
) -> Result<(), ImportError> {
    for character in &live.characters {
        if let Some(alliance) = &character.alliance {
            sqlx::query(
                "insert into alliances (id, name, ticker) values ($1, $2, $3)
                 on conflict (id) do nothing",
            )
            .bind(alliance.id)
            .bind(&alliance.name)
            .bind(&alliance.ticker)
            .execute(&mut *tx)
            .await?;
        }
        if let Some(corporation) = &character.corporation {
            sqlx::query(
                "insert into corporations (id, name, ticker, alliance_id) values ($1, $2, $3, $4)
                 on conflict (id) do nothing",
            )
            .bind(corporation.id)
            .bind(&corporation.name)
            .bind(&corporation.ticker)
            .bind(character.alliance.as_ref().map(|a| a.id))
            .execute(&mut *tx)
            .await?;
        }
        // A character already on another user stays there: that user signed in with it
        // more recently than the live app saw it. One nobody holds is claimed.
        let added = sqlx::query(
            "insert into characters (id, user_id, name, owner_hash, corporation_id, alliance_id)
             values ($1, $2, $3, $4,
                     (select id from corporations where id = $5),
                     (select id from alliances where id = $6))
             on conflict (id) do update set
                 user_id = excluded.user_id,
                 owner_hash = coalesce(characters.owner_hash, excluded.owner_hash)
             where characters.user_id is null",
        )
        .bind(character.id)
        .bind(user_id)
        .bind(&character.name)
        .bind(&character.owner_hash)
        .bind(character.corporation.as_ref().map(|c| c.id))
        .bind(character.alliance.as_ref().map(|a| a.id))
        .execute(&mut *tx)
        .await?;
        report.characters_added += u32::try_from(added.rows_affected()).unwrap_or(0);
    }

    let preferred = live
        .characters
        .iter()
        .find(|c| c.is_preferred)
        .unwrap_or(&live.characters[0]);
    sqlx::query(
        "update characters set is_preferred = true
         where id = $2 and user_id = $1
           and not exists (select 1 from characters where user_id = $1 and is_preferred)",
    )
    .bind(user_id)
    .bind(preferred.id)
    .execute(&mut *tx)
    .await?;
    Ok(())
}

async fn link_discord(
    tx: &mut sqlx::PgConnection,
    user_id: i64,
    live_id: i64,
    discord: &LiveDiscordAccount,
    report: &mut Report,
) -> Result<(), ImportError> {
    {
        let linked = sqlx::query(
            "insert into discord_accounts (user_id, discord_user_id, username, display_name, avatar)
             values ($1, $2, $3, $4, $5)
             on conflict do nothing",
        )
        .bind(user_id)
        .bind(&discord.discord_user_id)
        .bind(&discord.username)
        .bind(&discord.display_name)
        .bind(&discord.avatar)
        .execute(&mut *tx)
        .await?;
        if linked.rows_affected() == 1 {
            report.discord_links += 1;
        } else {
            report.warnings.push(format!(
                "live user {live_id}: Discord account not linked, this user or that Discord account is already linked here"
            ));
        }
    }
    Ok(())
}

async fn import_one_map(
    pool: &PgPool,
    map: &LiveMap,
    owner_character: i64,
    users: &HashMap<i64, i64>,
    guild_id: Option<&str>,
    report: &mut Report,
) -> Result<(), ImportError> {
    let owner_user: Option<i64> =
        sqlx::query_scalar("select user_id from characters where id = $1 and user_id is not null")
            .bind(owner_character)
            .fetch_optional(pool)
            .await?;
    let Some(owner_user) = owner_user else {
        report.warnings.push(format!(
            "live map {}: owner character {owner_character} belongs to no user, skipped",
            map.live_id
        ));
        return Ok(());
    };

    let parsed = parse_map(map)?;
    let actor = Actor {
        user_id: owner_user,
        character_id: owner_character,
    };
    let created = import_map_for_owner(pool, actor, parsed, None, map.description.as_deref())
        .await
        .map_err(|err| ImportError::Bundle(format!("live map {}: {err}", map.live_id)))?;

    sqlx::query(
        "update maps set
             is_public = coalesce($2, is_public),
             ghost_unlinked_wormholes = coalesce($3, ghost_unlinked_wormholes),
             eve_scout_sync = coalesce($4, eve_scout_sync),
             eve_scout_max_jumps = coalesce($5, eve_scout_max_jumps)
         where id = $1",
    )
    .bind(created.id)
    .bind(map.is_public)
    .bind(map.ghost_unlinked_wormholes)
    .bind(map.eve_scout_sync)
    .bind(map.eve_scout_max_jumps.map(|j| j.clamp(0, 50)))
    .execute(pool)
    .await?;
    sqlx::query("insert into live_import_maps (live_map_id, map_id) values ($1, $2)")
        .bind(map.live_id)
        .bind(created.id)
        .execute(pool)
        .await?;
    report.maps_imported += 1;

    if discord_matches(map, guild_id)
        && let Some(discord) = &map.discord
    {
        let role = if discord.permission == "viewer" {
            "viewer"
        } else {
            "member"
        };
        sqlx::query("update maps set discord_member_access = true where id = $1")
            .bind(created.id)
            .execute(pool)
            .await?;
        report.discord_maps += 1;
        let granted: Vec<i64> = discord
            .grants
            .iter()
            .filter_map(|g| users.get(&g.live_user_id).copied())
            .collect();
        let written = sqlx::query(
            "insert into map_access (map_id, subject_type, subject_id, role, grant_source)
             select $1, 'character', c.id, $3::map_role, $4
             from characters c
             where c.user_id = any($2)
             on conflict (map_id, subject_id) do nothing",
        )
        .bind(created.id)
        .bind(&granted)
        .bind(role)
        .bind(DISCORD_SOURCE)
        .execute(pool)
        .await?;
        report.discord_grants += written.rows_affected();
    }
    Ok(())
}
