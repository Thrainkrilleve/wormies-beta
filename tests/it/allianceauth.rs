//! Alliance Auth accounts, group and state grants, and the map-creator group.
//!
//! Provider selection, claim mapping and the token broker are unit-tested next to that
//! code. What needs a database is the role a user actually gets.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use axum::http::StatusCode;

use crate::common;

use common::{add_character, new_user, world};
use wormholesystems::allianceauth;
use wormholesystems::allowlist::{AffiliationAllowlist, CreatorRule};
use wormholesystems::app::AuthMode;
use wormholesystems::config::{AllianceAuthConfig, AllianceAuthEnv};
use wormholesystems::db::PgTokenStore;
use wormholesystems::esi::{Token, TokenStore};
use wormholesystems::maps::access::{self, SetAccess, effective_role, named_subject_id};
use wormholesystems::maps::map::may_create_map;
use wormholesystems::maps::{Role, SubjectType};

fn config() -> AllianceAuthConfig {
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

#[tokio::test]
async fn the_effective_role_is_the_highest_grant() {
    let (pool, _db) = common::db::fresh().await;
    let w = world(&pool).await;
    let user = new_user(&pool).await;
    add_character(&pool, user, 1002, 2002, None).await;
    allianceauth::store_membership(&pool, user, &["Mappers".into()], Some("Member"))
        .await
        .unwrap();

    let group = named_subject_id(SubjectType::AaGroup, "Mappers").unwrap();
    let state = named_subject_id(SubjectType::AaState, "Member").unwrap();
    assert!(group < 0 && state < 0);
    assert_eq!(
        named_subject_id(SubjectType::AaGroup, "mappers"),
        Some(group)
    );

    access::set_access(
        &pool,
        w.owner,
        SetAccess {
            map_id: w.map_id,
            subject_type: SubjectType::Character,
            subject_id: 1002,
            role: Role::Viewer,
            expires_at: None,
        },
    )
    .await
    .unwrap();
    access::set_access(
        &pool,
        w.owner,
        SetAccess {
            map_id: w.map_id,
            subject_type: SubjectType::AaState,
            subject_id: state,
            role: Role::Member,
            expires_at: None,
        },
    )
    .await
    .unwrap();
    access::set_access(
        &pool,
        w.owner,
        SetAccess {
            map_id: w.map_id,
            subject_type: SubjectType::AaGroup,
            subject_id: group,
            role: Role::Manager,
            expires_at: None,
        },
    )
    .await
    .unwrap();

    assert_eq!(
        effective_role(&pool, w.map_id, user).await.unwrap(),
        Some(Role::Manager)
    );

    let outsider = new_user(&pool).await;
    add_character(&pool, outsider, 1003, 2003, None).await;
    assert_eq!(
        effective_role(&pool, w.map_id, outsider).await.unwrap(),
        None
    );

    // A group the server has never seen cannot be granted: the id would not match a name.
    let err = access::set_access(
        &pool,
        w.owner,
        SetAccess {
            map_id: w.map_id,
            subject_type: SubjectType::AaGroup,
            subject_id: named_subject_id(SubjectType::AaGroup, "Unknown").unwrap(),
            role: Role::Viewer,
            expires_at: None,
        },
    )
    .await;
    assert!(err.is_err(), "{err:?}");
}

#[tokio::test]
async fn a_creator_group_is_an_alternative_to_affiliation_ids() {
    let (pool, _db) = common::db::fresh().await;
    let user = new_user(&pool).await;
    add_character(&pool, user, 1004, 2004, None).await;
    let actor = wormholesystems::maps::Actor {
        user_id: user,
        character_id: 1004,
    };
    let rule = CreatorRule {
        affiliations: AffiliationAllowlist::new([9999]),
        allianceauth_group: Some("Mappers".into()),
    };
    assert!(!may_create_map(&pool, actor, &rule).await.unwrap());

    allianceauth::store_membership(&pool, user, &["Mappers".into()], None)
        .await
        .unwrap();
    assert!(may_create_map(&pool, actor, &rule).await.unwrap());

    // The affiliation list still qualifies on its own.
    let by_corp = CreatorRule {
        affiliations: AffiliationAllowlist::new([2004]),
        allianceauth_group: Some("Nobody".into()),
    };
    assert!(may_create_map(&pool, actor, &by_corp).await.unwrap());
}

#[tokio::test]
async fn an_esi_refresh_token_in_the_claims_is_not_stored() {
    let (pool, _db) = common::db::fresh().await;
    let secret = "esi-refresh-do-not-store";
    let document = serde_json::json!({
        "sub": "77",
        "character_id": 1100,
        "character_name": "Main",
        "permissions": ["wormholesystems.access_wormholesystems"],
        "groups": ["Mappers"],
        "state": "Member",
        "characters": [{
            "character_id": 1100,
            "character_name": "Main",
            "scopes": ["esi-location.read_online.v1"],
            "refresh_token": secret,
            "access_token": "esi-access-do-not-store"
        }]
    });
    let config = config();
    let profile = allianceauth::parse(&document, &config).unwrap();
    assert!(profile.admitted(&config));
    assert!(!format!("{profile:?}").contains(secret));

    let synced =
        allianceauth::upsert_account(&pool, &profile, &linked(&profile), "oidc-refresh", None)
            .await
            .unwrap();

    let esi_refresh: Option<String> =
        sqlx::query_scalar("select refresh_token from esi_tokens where character_id = 1100")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(esi_refresh, None);
    let leaked: i64 = sqlx::query_scalar(
        "select count(*) from esi_tokens
         where access_token = $1 or refresh_token = $1 or refresh_token = 'oidc-refresh'",
    )
    .bind(secret)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(leaked, 0);

    let oidc: String =
        sqlx::query_scalar("select refresh_token from aa_credentials where user_id = $1")
            .bind(synced.user_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(oidc, "oidc-refresh");

    let aa_user: String = sqlx::query_scalar("select aa_user_id from users where id = $1")
        .bind(synced.user_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(aa_user, "77");
}

fn linked(profile: &allianceauth::AaProfile) -> Vec<allianceauth::LinkedCharacter> {
    profile
        .characters
        .iter()
        .map(|character| allianceauth::LinkedCharacter {
            character_id: character.character_id,
            name: character.name.clone(),
            owner_hash: character.owner_hash.clone(),
            corporation_id: None,
            alliance_id: None,
            corporation: None,
            alliance: None,
            scopes: character.scopes.clone(),
        })
        .collect()
}

/// A character added with EVE SSO to an Alliance Auth account, which Alliance Auth does not
/// hold, survives the next sync, and so does an EVE token on one Alliance Auth does hold.
/// One that only Alliance Auth ever lent a token for is dropped once Alliance Auth drops it.
#[tokio::test]
async fn characters_added_with_eve_survive_an_alliance_auth_sync() {
    let (pool, _db) = common::db::fresh().await;
    let document = serde_json::json!({
        "sub": "88",
        "character_id": 2100,
        "character_name": "Main",
        "permissions": ["wormholesystems.access_wormholesystems"],
        "state": "Member",
        "characters": [
            {"character_id": 2100, "character_name": "Main", "scopes": []},
            {"character_id": 2200, "character_name": "Old alt", "scopes": []}
        ]
    });
    let config = config();
    let profile = allianceauth::parse(&document, &config).unwrap();
    let synced = allianceauth::upsert_account(&pool, &profile, &linked(&profile), "r", None)
        .await
        .unwrap();
    let user = synced.user_id;

    // The scanner, added here with EVE SSO, and an EVE token granted for the main.
    add_character(&pool, user, 2300, 98_000_001, None).await;
    let store = PgTokenStore::new(pool.clone());
    for id in [2100, 2300] {
        store
            .save(
                id,
                &Token {
                    access_token: "access".into(),
                    refresh_token: format!("eve-{id}"),
                    expires_at: SystemTime::now() + Duration::from_mins(20),
                    scopes: vec!["esi-location.read_location.v1".into()],
                },
            )
            .await
            .unwrap();
    }

    // Alliance Auth no longer lists the old alt.
    let document = serde_json::json!({
        "sub": "88",
        "character_id": 2100,
        "character_name": "Main",
        "permissions": ["wormholesystems.access_wormholesystems"],
        "state": "Member",
        "characters": [{"character_id": 2100, "character_name": "Main", "scopes": []}]
    });
    let profile = allianceauth::parse(&document, &config).unwrap();
    allianceauth::upsert_account(&pool, &profile, &linked(&profile), "r", None)
        .await
        .unwrap();

    let mut held: Vec<i64> = sqlx::query_scalar("select id from characters where user_id = $1")
        .bind(user)
        .fetch_all(&pool)
        .await
        .unwrap();
    held.sort_unstable();
    assert_eq!(held, vec![2100, 2300]);
    for id in [2100, 2300] {
        let token = store.load(id).await.unwrap().expect("EVE token kept");
        assert_eq!(token.refresh_token, format!("eve-{id}"));
    }
}

/// The router with Alliance Auth as the only provider.
fn aa_app(pool: &sqlx::PgPool) -> axum::Router {
    aa_app_with(pool, config())
}

/// The router with EVE SSO beside Alliance Auth (`ALLIANCEAUTH_ONLY=false`).
fn aa_and_eve_app(pool: &sqlx::PgPool) -> axum::Router {
    let mut config = config();
    config.eve_sso = true;
    aa_app_with(pool, config)
}

fn aa_app_with(pool: &sqlx::PgPool, config: AllianceAuthConfig) -> axum::Router {
    let mut state = common::app::state(pool);
    state.auth = AuthMode::AllianceAuth(Arc::new(allianceauth::Client::from_endpoints(
        reqwest::Client::new(),
        config,
        "https://auth.example.com/o/authorize/".into(),
        "https://auth.example.com/o/token/".into(),
        "https://auth.example.com/o/userinfo/".into(),
    )));
    wormholesystems::app::router(state)
}

/// Where a sign-in started at `path` sends the browser.
async fn sign_in_goes_to(app: &axum::Router, path: &str, cookie: Option<&str>) -> String {
    let response = common::app::get(app.clone(), path, cookie).await;
    assert_eq!(response.status, StatusCode::SEE_OTHER, "{path}");
    response.location().expect("a redirect").to_string()
}

/// The Alliance Auth plugin's sidebar link opens `/auth/allianceauth?add_to_account=1`,
/// the Laravel build's address. It has to start the same sign-in as `/auth/login`.
#[tokio::test]
async fn the_plugins_sidebar_link_starts_the_sign_in() {
    let (pool, _db) = common::db::fresh().await;
    let app = aa_app(&pool);
    for path in ["/auth/allianceauth?add_to_account=1", "/auth/login"] {
        let location = sign_in_goes_to(&app, path, None).await;
        assert!(
            location.starts_with("https://auth.example.com/o/authorize/?"),
            "{path}: {location}"
        );
    }
}

/// `ALLIANCEAUTH_ONLY=false`, as on the Laravel build: `/eve` signs in with EVE SSO beside
/// Alliance Auth, and every account adds characters there, Alliance Auth ones included;
/// `/auth/allianceauth?link=true` still syncs what Alliance Auth holds.
#[tokio::test]
async fn eve_sso_beside_alliance_auth() {
    let (pool, _db) = common::db::fresh().await;
    let w = common::world(&pool).await;
    // An account made by EVE SSO: no Alliance Auth identity.
    let session = common::app::session_cookie(&pool, w.owner).await;
    let eve = "http://127.0.0.1:0/authorize?";
    let aa = "https://auth.example.com/o/authorize/?";

    let both = aa_and_eve_app(&pool);
    for path in ["/eve", "/auth/eve/login", "/eve?return_to=%2Fmaps"] {
        let location = sign_in_goes_to(&both, path, None).await;
        assert!(location.starts_with(eve), "{path}: {location}");
    }
    let location = sign_in_goes_to(&both, "/auth/login", None).await;
    assert!(location.starts_with(aa), "{location}");
    let location = sign_in_goes_to(&both, "/auth/login?link=true", Some(&session)).await;
    assert!(location.starts_with(eve), "{location}");

    // The same account, now with an Alliance Auth identity.
    sqlx::query("update users set aa_user_id = '99' where id = $1")
        .bind(w.owner.user_id)
        .execute(&pool)
        .await
        .unwrap();
    for path in [
        "/auth/login?link=true",
        "/auth/login?scopes=esi-location.read_location.v1",
    ] {
        let location = sign_in_goes_to(&both, path, Some(&session)).await;
        assert!(location.starts_with(eve), "{path}: {location}");
    }
    let location = sign_in_goes_to(&both, "/auth/allianceauth?link=true", Some(&session)).await;
    assert!(location.starts_with(aa), "{location}");

    let only = aa_app(&pool);
    let response = common::app::get(only.clone(), "/eve", None).await;
    assert_eq!(response.status, StatusCode::NOT_FOUND);
    let location = sign_in_goes_to(&only, "/auth/login?link=true", Some(&session)).await;
    assert!(location.starts_with(aa), "{location}");
}
