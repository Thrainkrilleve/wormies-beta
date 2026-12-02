//! Jumps the location poller maps by itself, with or without a map open.

use crate::common;

use common::map::place;
use common::{SYS_A, SYS_B, SYS_C, member_with_role, world};
use sqlx::PgPool;
use wormholesystems::maps::autotrack::{map_found, map_jump};
use wormholesystems::maps::ignored::{AddIgnoredSystem, add_ignored_system};
use wormholesystems::maps::jumps::record_transit;
use wormholesystems::maps::map::{GetMap, get_map};
use wormholesystems::maps::signatures::{AddSignature, add_signature, list_signatures};
use wormholesystems::maps::tracking::{TrackJump, track_jump};
use wormholesystems::maps::{Actor, MapSystemView, Role, SignatureGroup};

/// Share movements on the map, built by the given characters (none: the acting one).
async fn track(pool: &PgPool, map_id: i64, user_id: i64, characters: &[i64]) {
    sqlx::query(
        "insert into map_user_settings (map_id, user_id, tracking_allowed, tracked_character_ids)
         values ($1, $2, true, $3)
         on conflict (map_id, user_id) do update
         set tracking_allowed = true, tracked_character_ids = excluded.tracked_character_ids",
    )
    .bind(map_id)
    .bind(user_id)
    .bind(characters)
    .execute(pool)
    .await
    .expect("insert map_user_settings");
}

async fn placed(pool: &PgPool, actor: Actor, map_id: i64) -> Vec<i64> {
    let mut ids: Vec<i64> = get_map(pool, actor, GetMap { map_id })
        .await
        .expect("get_map")
        .systems
        .iter()
        .filter_map(MapSystemView::solar_system_id)
        .collect();
    ids.sort_unstable();
    ids
}

async fn connections(pool: &PgPool, map_id: i64) -> i64 {
    sqlx::query_scalar("select count(*) from map_connections where map_id = $1")
        .bind(map_id)
        .fetch_one(pool)
        .await
        .expect("count connections")
}

/// The poller's jump goes on the map with nobody looking, once, and the transit it
/// recorded a moment earlier counts on the new connection.
#[tokio::test]
async fn a_jump_out_of_the_chain_is_mapped_with_no_map_open() {
    let (pool, _db) = common::db::fresh().await;
    let w = world(&pool).await;
    let pilot = w.owner.character_id;
    place(&pool, w.owner, w.map_id, SYS_A).await;
    track(&pool, w.map_id, w.owner.user_id, &[pilot]).await;

    record_transit(&pool, pilot, SYS_A, SYS_B).await.unwrap();
    map_jump(&pool, pilot, SYS_A, SYS_B).await.unwrap();
    assert_eq!(placed(&pool, w.owner, w.map_id).await, vec![SYS_A, SYS_B]);
    assert_eq!(connections(&pool, w.map_id).await, 1);
    let unclaimed: i64 =
        sqlx::query_scalar("select count(*) from map_connection_jumps where connection_id is null")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(unclaimed, 0);

    // The same jump seen again, or flown back, draws nothing new.
    map_jump(&pool, pilot, SYS_A, SYS_B).await.unwrap();
    map_jump(&pool, pilot, SYS_B, SYS_A).await.unwrap();
    assert_eq!(connections(&pool, w.map_id).await, 1);

    // And the chain grows from the system it reached.
    map_jump(&pool, pilot, SYS_B, SYS_C).await.unwrap();
    assert_eq!(
        placed(&pool, w.owner, w.map_id).await,
        vec![SYS_A, SYS_B, SYS_C]
    );
}

/// Only a jump out of a placed system, by a pilot who builds the map, on a map they share
/// their movements on and may edit.
#[tokio::test]
async fn only_tracked_pilots_extend_the_chain() {
    let (pool, _db) = common::db::fresh().await;
    let w = world(&pool).await;
    let pilot = w.owner.character_id;
    place(&pool, w.owner, w.map_id, SYS_A).await;

    // Sharing off.
    map_jump(&pool, pilot, SYS_A, SYS_B).await.unwrap();
    assert_eq!(connections(&pool, w.map_id).await, 0);

    // Sharing on, but the map is built by another of their characters.
    track(&pool, w.map_id, w.owner.user_id, &[pilot + 1]).await;
    map_jump(&pool, pilot, SYS_A, SYS_B).await.unwrap();
    assert_eq!(connections(&pool, w.map_id).await, 0);

    // Not out of the chain.
    track(&pool, w.map_id, w.owner.user_id, &[pilot]).await;
    map_jump(&pool, pilot, SYS_B, SYS_C).await.unwrap();
    assert_eq!(connections(&pool, w.map_id).await, 0);

    // A viewer may not edit the map, so their jumps stay off it.
    let viewer = member_with_role(&pool, w.owner, w.map_id, 1002, 2002, Role::Viewer).await;
    track(&pool, w.map_id, viewer.user_id, &[viewer.character_id]).await;
    map_jump(&pool, viewer.character_id, SYS_A, SYS_B)
        .await
        .unwrap();
    assert_eq!(connections(&pool, w.map_id).await, 0);

    // With none chosen, the character a session acts as builds it.
    track(&pool, w.map_id, w.owner.user_id, &[]).await;
    wormholesystems::session::create_session(&pool, w.owner.user_id, pilot)
        .await
        .unwrap();
    map_jump(&pool, pilot, SYS_A, SYS_B).await.unwrap();
    assert_eq!(connections(&pool, w.map_id).await, 1);
}

/// An open map asks which signature it was after the server drew the jump: the answer
/// links that signature to the drawn connection and names the system, rather than drawing
/// it a second time.
#[tokio::test]
async fn the_signature_answer_links_the_drawn_connection() {
    let (pool, _db) = common::db::fresh().await;
    let w = world(&pool).await;
    let pilot = w.owner.character_id;
    let a = place(&pool, w.owner, w.map_id, SYS_A).await;
    track(&pool, w.map_id, w.owner.user_id, &[pilot]).await;
    let signature = add_signature(
        &pool,
        w.owner,
        AddSignature {
            map_id: w.map_id,
            solar_system_id: SYS_A,
            signature_id: "ABC-123".into(),
            group: SignatureGroup::Unknown,
            ..Default::default()
        },
    )
    .await
    .unwrap()
    .id;

    map_jump(&pool, pilot, SYS_A, SYS_B).await.unwrap();
    track_jump(
        &pool,
        w.owner,
        TrackJump {
            map_id: w.map_id,
            from_map_solar_system_id: a,
            to_solar_system_id: SYS_B,
            x: 0.0,
            y: 0.0,
            signature_pk: Some(signature),
            alias: Some("B1".into()),
            size: None,
            mass_status: None,
            time_status: None,
        },
    )
    .await
    .unwrap();

    assert_eq!(connections(&pool, w.map_id).await, 1);
    let connection: i64 = sqlx::query_scalar("select id from map_connections where map_id = $1")
        .bind(w.map_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    let signatures = list_signatures(&pool, w.owner, w.map_id).await.unwrap();
    assert_eq!(signatures[0].connection_id, Some(connection));
    let alias: Option<String> = sqlx::query_scalar(
        "select alias from map_solar_systems where map_id = $1 and solar_system_id = $2",
    )
    .bind(w.map_id)
    .bind(SYS_B)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(alias.as_deref(), Some("B1"));
}

/// Make a seeded system wormhole space, as a C3.
async fn wormhole(pool: &PgPool, solar_system_id: i64) {
    sqlx::query("update solar_systems set wormhole_class_id = 3 where id = $1")
        .bind(solar_system_id)
        .execute(pool)
        .await
        .expect("update solar_systems");
}

/// A pilot found in a wormhole the map lacks puts it there, unconnected, once; the chain
/// then grows from it.
#[tokio::test]
async fn the_wormhole_a_pilot_logs_in_to_goes_on_the_map() {
    let (pool, _db) = common::db::fresh().await;
    let w = world(&pool).await;
    let pilot = w.owner.character_id;
    place(&pool, w.owner, w.map_id, SYS_A).await;
    track(&pool, w.map_id, w.owner.user_id, &[pilot]).await;
    wormhole(&pool, SYS_B).await;

    map_found(&pool, pilot, SYS_B).await.unwrap();
    assert_eq!(placed(&pool, w.owner, w.map_id).await, vec![SYS_A, SYS_B]);
    assert_eq!(connections(&pool, w.map_id).await, 0);

    // Seen again: already there.
    map_found(&pool, pilot, SYS_B).await.unwrap();
    assert_eq!(placed(&pool, w.owner, w.map_id).await, vec![SYS_A, SYS_B]);

    map_jump(&pool, pilot, SYS_B, SYS_C).await.unwrap();
    assert_eq!(connections(&pool, w.map_id).await, 1);
}

/// Known space, a map that keeps the system off, and a pilot who does not build the map
/// add nothing.
#[tokio::test]
async fn only_a_tracked_pilot_in_wormhole_space_adds_a_system() {
    let (pool, _db) = common::db::fresh().await;
    let w = world(&pool).await;
    let pilot = w.owner.character_id;
    place(&pool, w.owner, w.map_id, SYS_A).await;

    // Sharing off.
    wormhole(&pool, SYS_B).await;
    map_found(&pool, pilot, SYS_B).await.unwrap();
    assert_eq!(placed(&pool, w.owner, w.map_id).await, vec![SYS_A]);

    // Known space.
    track(&pool, w.map_id, w.owner.user_id, &[pilot]).await;
    map_found(&pool, pilot, SYS_C).await.unwrap();
    assert_eq!(placed(&pool, w.owner, w.map_id).await, vec![SYS_A]);

    // Built by another of their characters.
    track(&pool, w.map_id, w.owner.user_id, &[pilot + 1]).await;
    map_found(&pool, pilot, SYS_B).await.unwrap();
    assert_eq!(placed(&pool, w.owner, w.map_id).await, vec![SYS_A]);

    // Kept off the map.
    track(&pool, w.map_id, w.owner.user_id, &[pilot]).await;
    add_ignored_system(
        &pool,
        w.owner,
        AddIgnoredSystem {
            map_id: w.map_id,
            solar_system_id: SYS_B,
        },
    )
    .await
    .expect("add_ignored_system");
    map_found(&pool, pilot, SYS_B).await.unwrap();
    assert_eq!(placed(&pool, w.owner, w.map_id).await, vec![SYS_A]);
}
