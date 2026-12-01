//! Keep opted-in maps aligned with EVE Scout's public Thera and Turnur holes.
//!
//! A pass adds what the feed has and removes managed connections the feed no longer
//! lists. A failed fetch does not add or remove anything. Hand-drawn connections are
//! not managed, so they stay. A hole is kept only when its far side is within the
//! map's stargate-jump limit of home or a pinned system. No home and no pin keeps
//! nothing. Wormholes already on the map are not shortcuts for this check.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use sqlx::PgPool;

use super::Actor;
use super::eve_scout::{AddEveScoutConnections, EveScoutHole, HUBS, add_eve_scout_connections};
use crate::alerts::proximity::Universe;
use crate::integrations::eve_scout::EveScout;
use crate::maps::connection::{RemoveConnection, remove_connection};

const EVERY: Duration = Duration::from_mins(30);

/// Whether a manager wants the half-hour import.
#[derive(Debug, Clone, Copy)]
pub enum SyncSwitch {
    Off,
    On,
}

pub fn start(pool: PgPool, scout: Arc<EveScout>) {
    crate::background::spawn_every("eve scout sync", EVERY, move || {
        let pool = pool.clone();
        let scout = Arc::clone(&scout);
        async move {
            let Ok(feed) = scout.try_connections().await else {
                tracing::warn!("eve scout sync skipped: the public feed did not answer");
                return Ok::<(), String>(());
            };
            let holes: Vec<(i64, Vec<EveScoutHole>)> = HUBS
                .iter()
                .map(|(id, _)| {
                    let holes = feed
                        .iter()
                        .filter(|row| row.hub_solar_system_id == *id)
                        .map(crate::integrations::eve_scout::EveScoutConnection::hole)
                        .collect();
                    (*id, holes)
                })
                .collect();
            let universe = Universe::load(&pool).await.map_err(|err| err.to_string())?;
            sync_enabled_maps(&pool, &holes, &universe).await
        }
    });
}

/// Apply one feed snapshot to every map that opted in.
pub async fn sync_enabled_maps(
    pool: &PgPool,
    holes_by_hub: &[(i64, Vec<EveScoutHole>)],
    universe: &Universe,
) -> Result<(), String> {
    let maps: Vec<i64> = sqlx::query_scalar("select id from maps where eve_scout_sync order by id")
        .fetch_all(pool)
        .await
        .map_err(|err| err.to_string())?;

    for map_id in maps {
        if let Err(err) = sync_map(pool, map_id, holes_by_hub, universe).await {
            tracing::warn!("eve scout sync map {map_id}: {err}");
        }
    }
    Ok(())
}

pub async fn sync_map(
    pool: &PgPool,
    map_id: i64,
    holes_by_hub: &[(i64, Vec<EveScoutHole>)],
    universe: &Universe,
) -> Result<(), String> {
    let Some(actor) = map_owner(pool, map_id).await? else {
        return Ok(());
    };
    let anchors = anchors(pool, map_id).await?;
    let max_jumps = max_jumps(pool, map_id).await?;

    let mut desired: HashSet<(i64, i64)> = HashSet::new();
    for (hub_id, holes) in holes_by_hub {
        let holes: Vec<EveScoutHole> = holes
            .iter()
            .filter(|hole| universe.within(&anchors, hole.solar_system_id, max_jumps))
            .cloned()
            .collect();
        for hole in &holes {
            desired.insert(pair(*hub_id, hole.solar_system_id));
        }
        if holes.is_empty() {
            continue;
        }
        add_eve_scout_connections(
            pool,
            actor,
            AddEveScoutConnections {
                map_id,
                hub_solar_system_id: *hub_id,
                at: None,
                holes: holes.clone(),
            },
        )
        .await
        .map_err(|err| err.to_string())?;
        for hole in holes {
            mark_managed(pool, map_id, *hub_id, hole.solar_system_id).await?;
        }
    }

    let managed: Vec<(i64, Option<i64>, Option<i64>)> = sqlx::query_as(
        "select c.id, a.solar_system_id, b.solar_system_id
         from map_connections c
         join map_solar_systems a on a.id = c.from_system
         join map_solar_systems b on b.id = c.to_system
         where c.map_id = $1 and c.eve_scout_managed
           and a.solar_system_id is not null and b.solar_system_id is not null",
    )
    .bind(map_id)
    .fetch_all(pool)
    .await
    .map_err(|err| err.to_string())?;

    for (connection_id, left, right) in managed {
        let (Some(left), Some(right)) = (left, right) else {
            continue;
        };
        if desired.contains(&pair(left, right)) {
            continue;
        }
        remove_connection(
            pool,
            actor,
            RemoveConnection {
                map_id,
                connection_id,
            },
        )
        .await
        .map_err(|err| err.to_string())?;
    }
    Ok(())
}

pub async fn set_enabled(pool: &PgPool, map_id: i64, switch: SyncSwitch) -> Result<(), String> {
    sqlx::query("update maps set eve_scout_sync = $2 where id = $1")
        .bind(map_id)
        .bind(matches!(switch, SyncSwitch::On))
        .execute(pool)
        .await
        .map_err(|err| err.to_string())?;
    Ok(())
}

/// Stargate jumps a public hole may sit from home or a pin. Zero means the far side
/// is itself an anchor. Outside 0..=50 is refused.
pub async fn set_max_jumps(pool: &PgPool, map_id: i64, max_jumps: i32) -> Result<(), String> {
    if !(0..=50).contains(&max_jumps) {
        return Err("eve scout jumps must be between 0 and 50".into());
    }
    sqlx::query("update maps set eve_scout_max_jumps = $2 where id = $1")
        .bind(map_id)
        .bind(max_jumps)
        .execute(pool)
        .await
        .map_err(|err| err.to_string())?;
    Ok(())
}

pub async fn is_enabled(pool: &PgPool, map_id: i64) -> Result<bool, String> {
    sqlx::query_scalar("select eve_scout_sync from maps where id = $1")
        .bind(map_id)
        .fetch_one(pool)
        .await
        .map_err(|err| err.to_string())
}

async fn anchors(pool: &PgPool, map_id: i64) -> Result<Vec<i64>, String> {
    sqlx::query_scalar(
        "select solar_system_id from map_solar_systems
         where map_id = $1
           and solar_system_id is not null
           and (is_home or is_pinned)",
    )
    .bind(map_id)
    .fetch_all(pool)
    .await
    .map_err(|err| err.to_string())
}

pub async fn max_jumps(pool: &PgPool, map_id: i64) -> Result<i32, String> {
    sqlx::query_scalar("select eve_scout_max_jumps from maps where id = $1")
        .bind(map_id)
        .fetch_one(pool)
        .await
        .map_err(|err| err.to_string())
}

async fn map_owner(pool: &PgPool, map_id: i64) -> Result<Option<Actor>, String> {
    let row: Option<(i64, i64)> = sqlx::query_as(
        "select r.user_id, c.id
         from map_user_roles r
         join characters c on c.user_id = r.user_id
         where r.map_id = $1 and r.role::text = 'owner'
         order by c.id
         limit 1",
    )
    .bind(map_id)
    .fetch_optional(pool)
    .await
    .map_err(|err| err.to_string())?;
    Ok(row.map(|(user_id, character_id)| Actor {
        user_id,
        character_id,
    }))
}

async fn mark_managed(pool: &PgPool, map_id: i64, left: i64, right: i64) -> Result<(), String> {
    sqlx::query(
        "update map_connections c
         set eve_scout_managed = true
         from map_solar_systems a, map_solar_systems b
         where c.map_id = $1
           and c.from_system = a.id and c.to_system = b.id
           and ((a.solar_system_id = $2 and b.solar_system_id = $3)
             or (a.solar_system_id = $3 and b.solar_system_id = $2))",
    )
    .bind(map_id)
    .bind(left)
    .bind(right)
    .execute(pool)
    .await
    .map_err(|err| err.to_string())?;
    Ok(())
}

fn pair(left: i64, right: i64) -> (i64, i64) {
    if left < right {
        (left, right)
    } else {
        (right, left)
    }
}
