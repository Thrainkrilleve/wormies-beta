//! Mapping jumps from the location poller, with or without a map open.
//!
//! The poller sees every system change of a signed-in character. When one leaves a system a
//! map has placed and could have gone through a wormhole, the jump goes on that map the same
//! way the website's tracker puts it there: the lone unflown hole out of the system is
//! resolved to where it went, or else the system is placed beside the origin and connected.
//! Nobody is there to say which signature it was, so the connection starts unlinked; an
//! open map still asks, and the answer links the signature to this connection.
//!
//! Which characters build a map follows the website's rules: the pilots chosen in the map's
//! settings, or with none chosen the one a session acts as (or the preferred one). A
//! character a desktop app is mapping is left to it, since it sees the jump first and knows
//! the signature.
//!
//! A jump needs somewhere to start. A pilot who logs in (or is first seen after a restart)
//! inside a wormhole the map does not have puts that system on the map on its own, beside
//! home, so the jumps they make from there have an origin to hang off.

use sqlx::PgPool;

use super::error::{MapError, Result};
use super::ghost::{ResolveGhostSystem, free_position, resolve_ghost_system};
use super::naming::bookmark::is_wormhole_class;
use super::naming::{SuggestAlias, suggest_alias};
use super::solar_system::{AddSystem, add_system};
use super::tracking::{TrackJump, track_jump};
use super::{Actor, Role, access::Reader};

/// One map tab the jump goes on.
struct Target {
    map_id: i64,
    root_id: i64,
    origin_id: i64,
    origin_x: f64,
    origin_y: f64,
    suggest_alias: bool,
}

/// Put a jump the poller saw on every map that tracks this character. Called after
/// [`super::jumps::record_transit`], so the connection made here claims the transit it
/// recorded and the hole's mass counts it. Failures are the caller's to log; one map's
/// refusal does not stop the others.
pub async fn map_jump(pool: &PgPool, character_id: i64, from: i64, to: i64) -> Result<()> {
    if from == to || !super::jumps::could_be_a_hole(pool, from, to).await? {
        return Ok(());
    }
    let Some(user_id) =
        sqlx::query_scalar!("select user_id from characters where id = $1", character_id)
            .fetch_optional(pool)
            .await?
            .flatten()
    else {
        return Ok(());
    };
    let actor = Actor {
        user_id,
        character_id,
    };

    for target in targets(pool, actor, from, to).await? {
        if crate::pilots::desktop::mapping_on(character_id) == Some(target.root_id) {
            continue;
        }
        if let Err(err) = map_onto(pool, actor, &target, to).await {
            // A refusal is the map saying no (ignored system, abyssal space, a gate the
            // poll could not tell apart): nothing to report. Anything else is.
            match err {
                MapError::Validation(_) | MapError::Conflict(_) | MapError::NotFound => {
                    tracing::debug!(map_id = target.map_id, "jump not mapped: {err}");
                }
                err => return Err(err),
            }
        }
    }
    Ok(())
}

/// The map tabs this character's jump out of `from` belongs on: the user shares their
/// movements there and may edit it, the character is one that builds it, `from` is placed
/// on it, and it does not already connect `from` and `to`.
async fn targets(pool: &PgPool, actor: Actor, from: i64, to: i64) -> Result<Vec<Target>> {
    let rows = sqlx::query!(
        r#"select tab.id as "map_id!", mus.map_id as "root_id!", f.id as "origin_id!",
                  f.position_x as "origin_x!", f.position_y as "origin_y!",
                  mus.suggest_alias as "suggest_alias!"
           from map_user_settings mus
           join maps tab on coalesce(tab.parent_id, tab.id) = mus.map_id
           join map_solar_systems f on f.map_id = tab.id and f.solar_system_id = $2
           where mus.user_id = $1 and mus.tracking_allowed
             and exists (
                 select 1 from map_user_roles r
                 where r.map_id = mus.map_id and r.user_id = $1 and r.role <> 'viewer'
             )
             and (
                 $4 = any(mus.tracked_character_ids)
                 or (cardinality(mus.tracked_character_ids) = 0 and (
                     exists (select 1 from sessions s
                             where s.user_id = $1 and s.active_character_id = $4
                               and s.expires_at > now())
                     or exists (select 1 from characters c
                                where c.id = $4 and c.user_id = $1 and c.is_preferred)
                 ))
             )
             and not exists (
                 select 1 from map_connections c
                 join map_solar_systems a on a.id = c.from_system
                 join map_solar_systems b on b.id = c.to_system
                 where c.map_id = tab.id
                   and ((a.solar_system_id = $2 and b.solar_system_id = $3)
                        or (a.solar_system_id = $3 and b.solar_system_id = $2))
             )"#,
        actor.user_id,
        from,
        to,
        actor.character_id,
    )
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| Target {
            map_id: r.map_id,
            root_id: r.root_id,
            origin_id: r.origin_id,
            origin_x: r.origin_x,
            origin_y: r.origin_y,
            suggest_alias: r.suggest_alias,
        })
        .collect())
}

async fn map_onto(pool: &PgPool, actor: Actor, target: &Target, to: i64) -> Result<()> {
    // The chain already says there is exactly one unflown hole here: that is the one just
    // flown. One the map has named keeps its name.
    let ghosts = sqlx::query!(
        r#"select g.id, g.alias from map_connections c
           join map_solar_systems g
             on g.id = case when c.from_system = $2 then c.to_system else c.from_system end
           where c.map_id = $1 and (c.from_system = $2 or c.to_system = $2)
             and g.solar_system_id is null"#,
        target.map_id,
        target.origin_id,
    )
    .fetch_all(pool)
    .await?;
    if let [ghost] = ghosts.as_slice() {
        let alias = match ghost.alias {
            Some(_) => None,
            None => alias_for(pool, actor, target, to).await,
        };
        resolve_ghost_system(
            pool,
            actor,
            ResolveGhostSystem {
                map_id: target.map_id,
                map_solar_system_id: ghost.id,
                solar_system_id: Some(to),
                alias,
                ..ResolveGhostSystem::default()
            },
        )
        .await?;
        return Ok(());
    }

    let placed: Vec<(f64, f64)> = sqlx::query!(
        "select position_x, position_y from map_solar_systems where map_id = $1",
        target.map_id,
    )
    .fetch_all(pool)
    .await?
    .into_iter()
    .map(|r| (r.position_x, r.position_y))
    .collect();
    let (x, y) = free_position(&placed, (target.origin_x, target.origin_y));
    let alias = alias_for(pool, actor, target, to).await;
    track_jump(
        pool,
        actor,
        TrackJump {
            map_id: target.map_id,
            from_map_solar_system_id: target.origin_id,
            to_solar_system_id: to,
            x,
            y,
            signature_pk: None,
            alias,
            size: None,
            mass_status: None,
            time_status: None,
        },
    )
    .await
}

/// The name the map's strategy gives the system, when this user wants names suggested and
/// the system has none yet. A name is a nicety: the jump goes on the map without one.
async fn alias_for(pool: &PgPool, actor: Actor, target: &Target, to: i64) -> Option<String> {
    if !target.suggest_alias {
        return None;
    }
    let named = sqlx::query_scalar!(
        "select alias from map_solar_systems where map_id = $1 and solar_system_id = $2",
        target.map_id,
        to,
    )
    .fetch_optional(pool)
    .await
    .ok()
    .flatten()
    .flatten();
    if named.is_some() {
        return None;
    }
    let reader = Reader {
        actor: Some(actor),
        role: Role::Member,
    };
    suggest_alias(
        pool,
        reader,
        target.map_id,
        SuggestAlias {
            origin: target.origin_id,
            target_system: Some(to),
            target_class: None,
        },
    )
    .await
    .ok()
    .and_then(|s| s.alias)
}

/// Put the wormhole system a pilot was found in, on logging in or on the poller's first look
/// at them, on every map they build that does not have it yet. Unconnected: nobody saw how
/// they got there. Known space is left alone; a pilot there is one gate route from the
/// chain, not a new piece of it.
pub async fn map_found(pool: &PgPool, character_id: i64, solar_system_id: i64) -> Result<()> {
    let class = sqlx::query_scalar!(
        "select wormhole_class_id from solar_systems where id = $1",
        solar_system_id,
    )
    .fetch_optional(pool)
    .await?
    .flatten();
    if !is_wormhole_class(class) {
        return Ok(());
    }
    let Some(user_id) =
        sqlx::query_scalar!("select user_id from characters where id = $1", character_id)
            .fetch_optional(pool)
            .await?
            .flatten()
    else {
        return Ok(());
    };
    let actor = Actor {
        user_id,
        character_id,
    };

    // The tabs this character builds that neither have the system nor keep it off.
    let tabs = sqlx::query!(
        r#"select tab.id as "map_id!", mus.map_id as "root_id!"
           from map_user_settings mus
           join maps tab on coalesce(tab.parent_id, tab.id) = mus.map_id
           where mus.user_id = $1 and mus.tracking_allowed
             and exists (
                 select 1 from map_user_roles r
                 where r.map_id = mus.map_id and r.user_id = $1 and r.role <> 'viewer'
             )
             and (
                 $3 = any(mus.tracked_character_ids)
                 or (cardinality(mus.tracked_character_ids) = 0 and (
                     exists (select 1 from sessions s
                             where s.user_id = $1 and s.active_character_id = $3
                               and s.expires_at > now())
                     or exists (select 1 from characters c
                                where c.id = $3 and c.user_id = $1 and c.is_preferred)
                 ))
             )
             and not exists (select 1 from map_solar_systems p
                             where p.map_id = tab.id and p.solar_system_id = $2)
             and not exists (select 1 from map_ignored_solar_systems i
                             where i.map_id = mus.map_id and i.solar_system_id = $2)"#,
        user_id,
        solar_system_id,
        character_id,
    )
    .fetch_all(pool)
    .await?;

    for tab in tabs {
        if crate::pilots::desktop::mapping_on(character_id) == Some(tab.root_id) {
            continue;
        }
        let placed = sqlx::query!(
            "select position_x, position_y, is_home from map_solar_systems where map_id = $1
             order by is_home desc, id",
            tab.map_id,
        )
        .fetch_all(pool)
        .await?;
        // Beside home, or the oldest system when there is none: near the chain, not on it.
        let base = placed
            .first()
            .map_or((0.0, 0.0), |p| (p.position_x, p.position_y));
        let spots: Vec<(f64, f64)> = placed
            .iter()
            .map(|p| (p.position_x, p.position_y))
            .collect();
        let (x, y) = free_position(&spots, base);
        let added = add_system(
            pool,
            actor,
            AddSystem {
                map_id: tab.map_id,
                solar_system_id,
                x,
                y,
                alias: None,
            },
        )
        .await;
        match added {
            Ok(_) => {}
            // Someone placed it in the meantime, or the map refused it: nothing to report.
            Err(err @ (MapError::Validation(_) | MapError::Conflict(_) | MapError::NotFound)) => {
                tracing::debug!(map_id = tab.map_id, "found system not mapped: {err}");
            }
            Err(err) => return Err(err),
        }
    }
    Ok(())
}
