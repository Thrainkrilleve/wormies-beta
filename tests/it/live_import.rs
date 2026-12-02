//! `import-live`: users, characters, Discord links and maps from the Laravel app's bundle,
//! and the first Alliance Auth login adopting the imported user.

use crate::common;

use common::{SYS_A, SYS_B, seed_universe};
use sqlx::PgPool;
use wormholesystems::allianceauth;
use wormholesystems::config::{AllianceAuthConfig, AllianceAuthEnv};
use wormholesystems::live_import::{Mode, parse_bundle, run};

const GUILD: &str = "510000000000000001";

fn map_export(name: &str) -> serde_json::Value {
    serde_json::json!({
        "format": "wormholesystems-map-export",
        "version": 1,
        "exported_at": "2026-12-01T00:00:00+00:00",
        "map_name": name,
        "sections": {
            "settings": {
                "name": name,
                "layout": "tree",
                "allow_layout_override": false,
                "constant_width_enabled": false,
                "bookmark_format_wormhole": "{alias} {sig} {class}",
                "bookmark_format_kspace": "{alias} {class} {sig} {name} {region}",
                "bookmark_format_return": "*{alias} {sig} {class}",
                "bookmark_alias_scheme": "numeric",
                "bookmark_ignored_alias": null,
                "home_solarsystem_id": SYS_A,
                "rally_solarsystem_id": null
            },
            "access": [
                {"entity_type": "corporation", "entity_id": 3001, "entity_name": "Example Corp",
                 "permission": "viewer", "expires_at": null}
            ],
            "solarsystems": [
                {"solarsystem_id": SYS_A, "alias": "HOME", "position_x": 0, "position_y": 0,
                 "pinned": true, "status": "friendly", "occupier_alias": null, "notes": null},
                {"solarsystem_id": SYS_B, "alias": null, "position_x": 200, "position_y": 0,
                 "pinned": false, "status": "unknown", "occupier_alias": null, "notes": null}
            ],
            "connections": [
                {"from_solarsystem_id": SYS_A, "to_solarsystem_id": SYS_B, "wormhole": null,
                 "type": "stargate", "mass_status": "fresh", "ship_size": "xlarge",
                 "lifetime": "healthy", "lifetime_updated_at": null, "connected_at": null,
                 "preserve_mass": false}
            ],
            "signatures": [],
            "routes": {"route_solarsystems": [], "ignored_solarsystems": []}
        }
    })
}

/// Two live users: the owner (two characters, a Discord link) and a member who got their
/// access from the map's Discord server.
fn bundle() -> String {
    serde_json::json!({
        "format": "wormies-live-bundle",
        "version": 1,
        "exported_at": "2026-12-01T00:00:00+00:00",
        "users": [
            {"live_id": 10, "characters": [
                {"id": 9100, "name": "Owner Main", "owner_hash": "hash-owner",
                 "corporation": {"id": 3001, "name": "Example Corp", "ticker": "EXC"},
                 "alliance": {"id": 4001, "name": "Example Alliance", "ticker": "EXA"},
                 "is_preferred": true},
                {"id": 9101, "name": "Owner Alt", "owner_hash": "hash-alt",
                 "corporation": null, "alliance": null, "is_preferred": false}
             ],
             "discord": {"discord_user_id": "410000000000000010", "username": "owner",
                         "display_name": "Owner", "avatar": null}},
            {"live_id": 11, "characters": [
                {"id": 9200, "name": "Member", "owner_hash": "hash-member",
                 "corporation": {"id": 3001, "name": "Example Corp", "ticker": "EXC"},
                 "alliance": null, "is_preferred": true}
             ],
             "discord": {"discord_user_id": "410000000000000011", "username": "member",
                         "display_name": null, "avatar": null}}
        ],
        "maps": [
            {"live_id": 5, "owner_character_id": 9100, "is_public": false,
             "ghost_unlinked_wormholes": true, "eve_scout_sync": true, "eve_scout_max_jumps": 7,
             "discord": {"guild_id": GUILD, "status": "active", "permission": "viewer",
                         "grants": [{"live_user_id": 11}]},
             "export": map_export("Home Chain")}
        ]
    })
    .to_string()
}

async fn user_of(pool: &PgPool, character: i64) -> Option<i64> {
    sqlx::query_scalar("select user_id from characters where id = $1")
        .bind(character)
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn imported_map(pool: &PgPool) -> i64 {
    sqlx::query_scalar("select map_id from live_import_maps where live_map_id = 5")
        .fetch_one(pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn users_characters_and_discord_links_come_over() {
    let (pool, _db) = common::db::fresh().await;
    seed_universe(&pool).await;
    let report = run(
        &pool,
        &parse_bundle(&bundle()).unwrap(),
        Some(GUILD),
        Mode::Write,
    )
    .await
    .unwrap();
    assert_eq!(report.users_created, 2);
    assert_eq!(report.discord_links, 2);
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);

    let owner = user_of(&pool, 9100).await.unwrap();
    assert_eq!(user_of(&pool, 9101).await, Some(owner));
    let preferred: i64 =
        sqlx::query_scalar("select id from characters where user_id = $1 and is_preferred")
            .bind(owner)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(preferred, 9100);
    let discord: String =
        sqlx::query_scalar("select discord_user_id from discord_accounts where user_id = $1")
            .bind(owner)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(discord, "410000000000000010");
}

#[tokio::test]
async fn maps_keep_their_owner_contents_settings_and_discord_access() {
    let (pool, _db) = common::db::fresh().await;
    seed_universe(&pool).await;
    let report = run(
        &pool,
        &parse_bundle(&bundle()).unwrap(),
        Some(GUILD),
        Mode::Write,
    )
    .await
    .unwrap();
    assert_eq!(report.maps_imported, 1);
    assert_eq!(report.discord_maps, 1);
    let map = imported_map(&pool).await;

    let owner: i64 = sqlx::query_scalar(
        "select subject_id from map_access where map_id = $1 and role = 'owner'",
    )
    .bind(map)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(owner, 9100);
    let systems: i64 =
        sqlx::query_scalar("select count(*) from map_solar_systems where map_id = $1")
            .bind(map)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(systems, 2);
    let corp_grant: String = sqlx::query_scalar(
        "select role::text from map_access where map_id = $1 and subject_id = 3001",
    )
    .bind(map)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(corp_grant, "viewer");

    let (sync, jumps, discord): (bool, i32, bool) = sqlx::query_as(
        "select eve_scout_sync, eve_scout_max_jumps, discord_member_access from maps where id = $1",
    )
    .bind(map)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(sync);
    assert_eq!(jumps, 7);
    assert!(discord);

    let (role, source): (String, Option<String>) = sqlx::query_as(
        "select role::text, grant_source from map_access where map_id = $1 and subject_id = 9200",
    )
    .bind(map)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(role, "viewer");
    assert_eq!(source.as_deref(), Some("discord"));
}

#[tokio::test]
async fn another_discord_server_does_not_carry_member_access() {
    let (pool, _db) = common::db::fresh().await;
    seed_universe(&pool).await;
    let report = run(
        &pool,
        &parse_bundle(&bundle()).unwrap(),
        Some("510000000000000099"),
        Mode::Write,
    )
    .await
    .unwrap();
    assert_eq!(report.maps_imported, 1);
    assert_eq!(report.discord_maps, 0);
    assert_eq!(report.warnings.len(), 1, "{:?}", report.warnings);
    let map = imported_map(&pool).await;
    let derived: i64 = sqlx::query_scalar(
        "select count(*) from map_access where map_id = $1 and grant_source = 'discord'",
    )
    .bind(map)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(derived, 0);
}

#[tokio::test]
async fn a_second_run_changes_nothing() {
    let (pool, _db) = common::db::fresh().await;
    seed_universe(&pool).await;
    let bundle = parse_bundle(&bundle()).unwrap();
    run(&pool, &bundle, Some(GUILD), Mode::Write).await.unwrap();
    let again = run(&pool, &bundle, Some(GUILD), Mode::Write).await.unwrap();
    assert_eq!(again.users_already_imported, 2);
    assert_eq!(again.users_created, 0);
    assert_eq!(again.maps_already_imported, 1);
    assert_eq!(again.maps_imported, 0);
    let maps: i64 = sqlx::query_scalar("select count(*) from maps")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(maps, 1);
}

#[tokio::test]
async fn a_dry_run_writes_nothing() {
    let (pool, _db) = common::db::fresh().await;
    seed_universe(&pool).await;
    let report = run(
        &pool,
        &parse_bundle(&bundle()).unwrap(),
        Some(GUILD),
        Mode::DryRun,
    )
    .await
    .unwrap();
    assert_eq!(report.users_created, 2);
    assert_eq!(report.maps_imported, 1);
    assert_eq!(report.discord_maps, 1);
    let (users, maps): (i64, i64) =
        sqlx::query_as("select (select count(*) from users), (select count(*) from maps)")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!((users, maps), (0, 0));

    // The dry run's counts are the ones the real run then reports.
    let real = run(
        &pool,
        &parse_bundle(&bundle()).unwrap(),
        Some(GUILD),
        Mode::Write,
    )
    .await
    .unwrap();
    assert!(report.characters_added > 0);
    assert!(report.discord_grants > 0);
    assert_eq!(report.characters_added, real.characters_added);
    assert_eq!(report.discord_grants, real.discord_grants);
    assert_eq!(report.discord_links, real.discord_links);
}

#[tokio::test]
async fn a_broken_map_stops_the_run_before_anything_is_written() {
    let mut value: serde_json::Value = serde_json::from_str(&bundle()).unwrap();
    value["maps"][0]["export"]["format"] = "something else".into();
    assert!(parse_bundle(&value.to_string()).is_err());
    assert!(parse_bundle(r#"{"format": "wormies-live-bundle", "version": 2}"#).is_err());
}

fn aa_config() -> AllianceAuthConfig {
    AllianceAuthConfig::parse(AllianceAuthEnv {
        base_url: Some("https://auth.example.com".into()),
        client_id: Some("client".into()),
        client_secret: Some("secret".into()),
        public_url: Some("http://localhost".into()),
        ..AllianceAuthEnv::default()
    })
    .unwrap()
    .unwrap()
}

async fn aa_login(pool: &PgPool, sub: &str, characters: &[(i64, &str, &str)]) -> i64 {
    let document = serde_json::json!({
        "sub": sub,
        "character_id": characters[0].0,
        "character_name": characters[0].1,
        "permissions": ["wormholesystems.access_wormholesystems"],
        "characters": characters.iter().map(|(id, name, hash)| serde_json::json!({
            "character_id": id,
            "character_name": name,
            "character_owner_hash": hash,
            "scopes": []
        })).collect::<Vec<_>>()
    });
    let profile = allianceauth::parse(&document, &aa_config()).unwrap();
    let linked = profile
        .characters
        .iter()
        .map(|c| allianceauth::LinkedCharacter {
            character_id: c.character_id,
            name: c.name.clone(),
            owner_hash: c.owner_hash.clone(),
            corporation_id: None,
            alliance_id: None,
            corporation: None,
            alliance: None,
            scopes: c.scopes.clone(),
        })
        .collect::<Vec<_>>();
    allianceauth::upsert_account(pool, &profile, &linked, "oidc-refresh", None)
        .await
        .unwrap()
        .user_id
}

#[tokio::test]
async fn the_first_alliance_auth_login_adopts_the_imported_user() {
    let (pool, _db) = common::db::fresh().await;
    seed_universe(&pool).await;
    run(
        &pool,
        &parse_bundle(&bundle()).unwrap(),
        Some(GUILD),
        Mode::Write,
    )
    .await
    .unwrap();
    let imported = user_of(&pool, 9100).await.unwrap();

    let signed_in = aa_login(
        &pool,
        "77",
        &[
            (9100, "Owner Main", "hash-owner"),
            (9101, "Owner Alt", "hash-alt"),
        ],
    )
    .await;
    assert_eq!(signed_in, imported, "the login made a new user instead");

    let (sub, discord): (Option<String>, i64) = sqlx::query_as(
        "select aa_user_id, (select count(*) from discord_accounts where user_id = $1)
         from users where id = $1",
    )
    .bind(imported)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(sub.as_deref(), Some("77"));
    assert_eq!(discord, 1, "the Discord link went missing");

    // The next login finds the user by its subject as usual.
    let again = aa_login(&pool, "77", &[(9100, "Owner Main", "hash-owner")]).await;
    assert_eq!(again, imported);
}

#[tokio::test]
async fn a_sold_character_does_not_bring_its_old_account() {
    let (pool, _db) = common::db::fresh().await;
    seed_universe(&pool).await;
    run(
        &pool,
        &parse_bundle(&bundle()).unwrap(),
        Some(GUILD),
        Mode::Write,
    )
    .await
    .unwrap();
    let imported = user_of(&pool, 9200).await.unwrap();

    let buyer = aa_login(&pool, "88", &[(9200, "Member", "hash-after-transfer")]).await;
    assert_ne!(buyer, imported);
    let discord: i64 =
        sqlx::query_scalar("select count(*) from discord_accounts where user_id = $1")
            .bind(buyer)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(discord, 0);
}
