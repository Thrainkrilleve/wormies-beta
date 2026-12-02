//! Persist an Alliance Auth login: one user per `sub`, its characters, and the
//! group and state membership map ACLs match.
//!
//! ESI refresh tokens are not written. `esi_tokens` gets a scope list with a null
//! refresh token so tracking knows the character is connected; the access token
//! itself is borrowed later from the broker.

use sqlx::PgPool;

use super::claims::{AaCharacter, AaProfile};
use crate::db::PgTokenStore;
use crate::entities::{self, EntityKind};
use crate::esi::EsiClient;
use crate::maps::SubjectType;
use crate::maps::access::named_subject_id;
use crate::session::{self, Entity};

/// A character ready to store, after ESI has filled in whatever the claims left out.
#[derive(Debug, Clone)]
pub struct LinkedCharacter {
    pub character_id: i64,
    pub name: String,
    pub owner_hash: Option<String>,
    pub corporation_id: Option<i64>,
    pub alliance_id: Option<i64>,
    pub corporation: Option<Entity>,
    pub alliance: Option<Entity>,
    pub scopes: Vec<String>,
}

#[derive(Debug)]
pub struct SyncedAccount {
    pub user_id: i64,
    pub character_id: i64,
}

#[derive(Debug, thiserror::Error)]
pub enum AccountError {
    #[error("this Alliance Auth account is not the one you are signed in as")]
    Mismatch,
    #[error("the Alliance Auth account has no EVE character")]
    NoCharacter,
    #[error("{0}")]
    Store(String),
    #[error(transparent)]
    Db(#[from] sqlx::Error),
}

/// Fill corporation and alliance ids from ESI when the claims did not carry them,
/// and name any organisation we are about to reference. A failure here leaves the
/// ids unset; the hourly affiliation refresh tries again.
pub(super) async fn resolve(
    pool: &PgPool,
    esi: &EsiClient,
    profile: &AaProfile,
) -> Vec<LinkedCharacter> {
    let mut characters = profile.characters.clone();
    let missing: Vec<i64> = characters
        .iter()
        .filter(|character| character.corporation_id.is_none())
        .map(|character| character.character_id)
        .collect();
    if !missing.is_empty() {
        match esi.affiliation(&missing).await {
            Ok(found) => {
                for affiliation in found {
                    if let Some(character) = characters
                        .iter_mut()
                        .find(|character| character.character_id == affiliation.character_id)
                    {
                        character.corporation_id = Some(affiliation.corporation_id);
                        if character.alliance_id.is_none() {
                            character.alliance_id = affiliation.alliance_id;
                        }
                    }
                }
            }
            Err(err) => {
                tracing::warn!("alliance auth: affiliation lookup skipped: {err}");
            }
        }
    }

    let corporations: Vec<i64> = characters.iter().filter_map(|c| c.corporation_id).collect();
    let alliances: Vec<i64> = characters.iter().filter_map(|c| c.alliance_id).collect();
    entities::ensure(pool, esi, EntityKind::Alliance, &alliances).await;
    entities::ensure(pool, esi, EntityKind::Corporation, &corporations).await;

    characters.into_iter().map(linked).collect()
}

fn linked(character: AaCharacter) -> LinkedCharacter {
    LinkedCharacter {
        corporation: entity(
            character.corporation_id,
            character.corporation_name,
            character.corporation_ticker,
        ),
        alliance: entity(
            character.alliance_id,
            character.alliance_name,
            character.alliance_ticker,
        ),
        character_id: character.character_id,
        name: character.name,
        owner_hash: character.owner_hash,
        corporation_id: character.corporation_id,
        alliance_id: character.alliance_id,
        scopes: character.scopes,
    }
}

fn entity(id: Option<i64>, name: Option<String>, ticker: Option<String>) -> Option<Entity> {
    Some(Entity {
        id: id?,
        name: nonempty(name)?,
        ticker: nonempty(ticker)?,
    })
}

fn nonempty(value: Option<String>) -> Option<String> {
    value.filter(|text| !text.trim().is_empty())
}

/// Create or reuse the user for `profile.user_id` and replace its roster and membership.
pub async fn upsert_account(
    pool: &PgPool,
    profile: &AaProfile,
    characters: &[LinkedCharacter],
    refresh_token: &str,
    link_user_id: Option<i64>,
) -> Result<SyncedAccount, AccountError> {
    let Some(main) = characters.first() else {
        return Err(AccountError::NoCharacter);
    };
    let mut tx = pool.begin().await?;
    let user_id = match find_user(&mut tx, &profile.user_id).await? {
        Some(existing) => {
            if link_user_id.is_some_and(|link| link != existing) {
                return Err(AccountError::Mismatch);
            }
            existing
        }
        None => match link_user_id {
            Some(link) => attach_subject(&mut tx, link, &profile.user_id).await?,
            None => match adoptable_user(&mut tx, characters).await? {
                Some(adopted) => attach_subject(&mut tx, adopted, &profile.user_id).await?,
                None => insert_user(&mut tx, &profile.user_id).await?,
            },
        },
    };

    let ids: Vec<i64> = characters.iter().map(|c| c.character_id).collect();
    for character in characters {
        store_character(&mut tx, user_id, character).await?;
    }
    detach_missing(&mut tx, user_id, &ids).await?;
    prefer_main(&mut tx, user_id, main.character_id).await?;
    retarget_sessions(&mut tx, user_id, main.character_id).await?;
    store_membership_tx(&mut tx, user_id, &profile.groups, profile.state.as_deref()).await?;
    sqlx::query!(
        "insert into aa_credentials (user_id, refresh_token)
         values ($1, $2)
         on conflict (user_id) do update
             set refresh_token = excluded.refresh_token, updated_at = now()",
        user_id,
        refresh_token,
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;

    let store = PgTokenStore::new(pool.clone());
    for character in characters {
        store
            .save_scopes(character.character_id, &character.scopes)
            .await
            .map_err(|err| AccountError::Store(err.to_string()))?;
    }

    Ok(SyncedAccount {
        user_id,
        character_id: main.character_id,
    })
}

/// Replace group and state rows for a user who is already signed in.
pub async fn store_membership(
    pool: &PgPool,
    user_id: i64,
    groups: &[String],
    state: Option<&str>,
) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    store_membership_tx(&mut tx, user_id, groups, state).await?;
    tx.commit().await?;
    Ok(())
}

/// The permission gate failed on a refresh. Sessions end and Alliance Auth grants stop
/// matching; the account and its characters stay for the next successful refresh.
pub(super) async fn suspend(pool: &PgPool, user_id: i64) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    sqlx::query!("delete from sessions where user_id = $1", user_id)
        .execute(&mut *tx)
        .await?;
    store_membership_tx(&mut tx, user_id, &[], None).await?;
    tx.commit().await?;
    Ok(())
}

async fn find_user(
    tx: &mut sqlx::PgConnection,
    aa_user_id: &str,
) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar!("select id from users where aa_user_id = $1", aa_user_id)
        .fetch_optional(&mut *tx)
        .await
}

/// A user with no Alliance Auth subject yet that already holds one of these characters:
/// one `import-live` brought over from the Laravel app, or one made by an EVE login. The
/// first Alliance Auth login takes it over, so its Discord link, maps and settings stay
/// instead of being left behind on a user that then loses every character. A character
/// whose owner hash changed since was sold, and does not carry its old owner's account.
/// When the characters sit on more than one such user, the main character's wins.
async fn adoptable_user(
    tx: &mut sqlx::PgConnection,
    characters: &[LinkedCharacter],
) -> Result<Option<i64>, sqlx::Error> {
    let Some(main) = characters.first() else {
        return Ok(None);
    };
    let ids: Vec<i64> = characters.iter().map(|c| c.character_id).collect();
    let hashes: Vec<Option<String>> = characters.iter().map(|c| c.owner_hash.clone()).collect();
    sqlx::query_scalar(
        "select u.id
         from unnest($1::bigint[], $2::text[]) as incoming(id, owner_hash)
         join characters c on c.id = incoming.id
         join users u on u.id = c.user_id
         where u.aa_user_id is null
           and (c.owner_hash is null or incoming.owner_hash is null
                or c.owner_hash = incoming.owner_hash)
         order by (c.id = $3) desc, u.id
         limit 1",
    )
    .bind(&ids)
    .bind(&hashes)
    .bind(main.character_id)
    .fetch_optional(&mut *tx)
    .await
}

async fn insert_user(tx: &mut sqlx::PgConnection, aa_user_id: &str) -> Result<i64, sqlx::Error> {
    let id = sqlx::query_scalar!(
        "insert into users (aa_user_id) values ($1) returning id",
        aa_user_id
    )
    .fetch_one(&mut *tx)
    .await?;
    Ok(id)
}

async fn attach_subject(
    tx: &mut sqlx::PgConnection,
    user_id: i64,
    aa_user_id: &str,
) -> Result<i64, AccountError> {
    let current = sqlx::query_scalar!("select aa_user_id from users where id = $1", user_id)
        .fetch_optional(&mut *tx)
        .await?;
    let Some(current) = current else {
        return Err(AccountError::Mismatch);
    };
    if current.as_deref().is_some_and(|have| have != aa_user_id) {
        return Err(AccountError::Mismatch);
    }
    sqlx::query!(
        "update users set aa_user_id = $2 where id = $1",
        user_id,
        aa_user_id
    )
    .execute(&mut *tx)
    .await?;
    Ok(user_id)
}

async fn store_character(
    tx: &mut sqlx::PgConnection,
    user_id: i64,
    character: &LinkedCharacter,
) -> Result<(), sqlx::Error> {
    if let Some(corporation) = &character.corporation {
        session::upsert_entities(&mut *tx, corporation, character.alliance.as_ref()).await?;
    }

    let previous = sqlx::query_scalar!(
        "select user_id from characters where id = $1",
        character.character_id
    )
    .fetch_optional(&mut *tx)
    .await?
    .flatten();

    sqlx::query!(
        "insert into characters (id, user_id, name, owner_hash, corporation_id, alliance_id)
         values (
             $1, $2, $3, $4,
             (select id from corporations where id = $5),
             (select id from alliances where id = $6)
         )
         on conflict (id) do update set
             user_id = excluded.user_id,
             name = excluded.name,
             owner_hash = excluded.owner_hash,
             corporation_id = excluded.corporation_id,
             alliance_id = excluded.alliance_id,
             is_preferred = case
                 when characters.user_id is distinct from excluded.user_id then false
                 else characters.is_preferred
             end,
             updated_at = now()",
        character.character_id,
        user_id,
        character.name,
        character.owner_hash,
        character.corporation_id,
        character.alliance_id,
    )
    .execute(&mut *tx)
    .await?;

    if let Some(previous) = previous
        && previous != user_id
    {
        sqlx::query!(
            "update characters set is_preferred = true
             where id = (select id from characters where user_id = $1 order by id limit 1)
               and not exists (select 1 from characters where user_id = $1 and is_preferred)",
            previous,
        )
        .execute(&mut *tx)
        .await?;
        sqlx::query!(
            "delete from users
             where id = $1 and not exists (select 1 from characters where user_id = $1)",
            previous,
        )
        .execute(&mut *tx)
        .await?;
    }
    Ok(())
}

async fn detach_missing(
    tx: &mut sqlx::PgConnection,
    user_id: i64,
    ids: &[i64],
) -> Result<(), sqlx::Error> {
    // A character added here with EVE SSO is not in Alliance Auth's list; it stays while
    // its EVE token works.
    sqlx::query!(
        "update characters set user_id = null, is_preferred = false
         where user_id = $1 and id <> all($2::bigint[])
           and not exists (
               select 1 from esi_tokens t
               where t.character_id = characters.id
                 and t.refresh_token is not null and t.rejected_at is null
           )",
        user_id,
        ids,
    )
    .execute(&mut *tx)
    .await?;
    Ok(())
}

async fn prefer_main(
    tx: &mut sqlx::PgConnection,
    user_id: i64,
    character_id: i64,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "update characters set is_preferred = true
         where id = $1 and user_id = $2
           and not exists (select 1 from characters where user_id = $2 and is_preferred)",
        character_id,
        user_id,
    )
    .execute(&mut *tx)
    .await?;
    Ok(())
}

async fn retarget_sessions(
    tx: &mut sqlx::PgConnection,
    user_id: i64,
    main_id: i64,
) -> Result<(), sqlx::Error> {
    // Only sessions acting as a character the account no longer holds.
    sqlx::query!(
        "update sessions set active_character_id = $2
         where user_id = $1
           and active_character_id not in (select id from characters where user_id = $1)",
        user_id,
        main_id,
    )
    .execute(&mut *tx)
    .await?;
    Ok(())
}

async fn store_membership_tx(
    tx: &mut sqlx::PgConnection,
    user_id: i64,
    groups: &[String],
    state: Option<&str>,
) -> Result<(), sqlx::Error> {
    let groups = deduped(groups);
    let mut names = Vec::with_capacity(groups.len());
    let mut ids = Vec::with_capacity(groups.len());
    for name in &groups {
        let Some(subject_id) = named_subject_id(SubjectType::AaGroup, name) else {
            continue;
        };
        names.push(name.clone());
        ids.push(subject_id);
    }
    sqlx::query!("delete from user_aa_groups where user_id = $1", user_id)
        .execute(&mut *tx)
        .await?;
    sqlx::query!(
        "insert into user_aa_groups (user_id, name, subject_id)
         select $1, name, subject_id
         from unnest($2::text[], $3::bigint[]) as g(name, subject_id)",
        user_id,
        &names,
        &ids,
    )
    .execute(&mut *tx)
    .await?;

    let state_name = state.map(str::trim).filter(|name| !name.is_empty());
    let state_id = state_name.and_then(|name| named_subject_id(SubjectType::AaState, name));
    sqlx::query!(
        "insert into user_aa_membership (user_id, state_name, state_subject_id, refreshed_at)
         values ($1, $2, $3, now())
         on conflict (user_id) do update set
             state_name = excluded.state_name,
             state_subject_id = excluded.state_subject_id,
             refreshed_at = now()",
        user_id,
        state_name,
        state_id,
    )
    .execute(&mut *tx)
    .await?;
    Ok(())
}

fn deduped(names: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for name in names {
        let trimmed = name.trim();
        if trimmed.is_empty()
            || out
                .iter()
                .any(|have: &String| super::claims::same_name(have, trimmed))
        {
            continue;
        }
        out.push(trimmed.to_string());
    }
    out
}
