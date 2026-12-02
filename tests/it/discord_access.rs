//! `/link` grants the configured role from Discord membership, and only on maps that
//! opted in. A grant set by hand wins, and unlinking removes only the derived rows.
//! Membership is checked again against a stubbed Discord: a definite "not a member" or a
//! missing role removes the derived grants, an error keeps them.

use std::sync::Arc;

use crate::common;

use sqlx::PgPool;
use wormholesystems::app::AppState;
use wormholesystems::config::{DiscordAccessRole, DiscordConfig, DiscordMapAccess};
use wormholesystems::discord::DiscordUser;
use wormholesystems::discord::access::{self, ConfirmError, MemberAccess, MemberCheck, Membership};
use wormholesystems::discord::commands;
use wormholesystems::discord::interactions::{CommandData, Interaction, Member};
use wormholesystems::maps::access::{SetAccess, set_access};
use wormholesystems::maps::{Role, SubjectType};

const GUILD: &str = "100";

fn access(role: DiscordAccessRole) -> DiscordMapAccess {
    DiscordMapAccess {
        guild_id: GUILD.into(),
        role,
        required_role_id: None,
        nickname_sync: false,
    }
}

fn discord(role: DiscordAccessRole) -> DiscordConfig {
    DiscordConfig {
        client_id: "1".into(),
        client_secret: "secret".into(),
        redirect_uri: "https://example.com/discord/callback".into(),
        public_key: "00".into(),
        bot_token: None,
        public_url: "https://example.com".into(),
        access: Some(access(role)),
    }
}

fn interaction(name: &str, guild: Option<&str>, discord_id: &str) -> Interaction {
    Interaction {
        kind: 2,
        data: Some(CommandData {
            name: name.into(),
            options: Vec::new(),
            resolved: None,
        }),
        guild_id: guild.map(str::to_string),
        channel_id: None,
        member: Some(Member {
            user: Some(DiscordUser {
                id: discord_id.into(),
                username: "pilot".into(),
                global_name: None,
                avatar: None,
            }),
            permissions: None,
        }),
        user: None,
    }
}

async fn role_of(pool: &PgPool, map_id: i64, subject: i64) -> Option<(String, Option<String>)> {
    sqlx::query_as(
        "select role::text, grant_source from map_access where map_id = $1 and subject_id = $2",
    )
    .bind(map_id)
    .bind(subject)
    .fetch_optional(pool)
    .await
    .expect("read the grant")
}

#[tokio::test]
async fn link_in_the_configured_server_grants_the_role_on_opted_in_maps() {
    let (pool, _db) = common::db::fresh().await;
    let w = common::world(&pool).await;
    let user = common::new_user(&pool).await;
    common::add_character(&pool, user, 1002, 2002, None).await;
    access::set_enabled(&pool, w.map_id, MemberAccess::On)
        .await
        .unwrap();
    let other = wormholesystems::maps::map::create_map(
        &pool,
        w.owner,
        &wormholesystems::allowlist::AffiliationAllowlist::default(),
        wormholesystems::maps::map::CreateMap {
            name: "Elsewhere".into(),
            description: None,
        },
    )
    .await
    .unwrap();

    let mut state = common::app::state(&pool);
    state.discord = Some(Arc::new(discord(DiscordAccessRole::Member)));
    let reply = commands::run(&state, &interaction("link", Some(GUILD), "9001")).await;
    let code = reply
        .rsplit('/')
        .next()
        .expect("the reply ends with the code");
    assert!(reply.contains("https://example.com/discord-access/link/"));

    let grants = access::confirm(&pool, user, code, Some(&access(DiscordAccessRole::Member)))
        .await
        .unwrap();
    assert_eq!(grants, 1);
    assert_eq!(
        role_of(&pool, w.map_id, 1002).await,
        Some(("member".into(), Some("discord".into())))
    );
    assert_eq!(role_of(&pool, other.id, 1002).await, None);
    // The page opens the map after linking: only the opted-in one is offered.
    let maps = access::enabled_maps(&pool).await.expect("enabled maps");
    assert_eq!(
        maps.iter().map(|(id, _)| *id).collect::<Vec<_>>(),
        vec![w.map_id]
    );
}

#[tokio::test]
async fn a_hand_grant_wins_and_unlink_removes_only_the_discord_one() {
    let (pool, _db) = common::db::fresh().await;
    let w = common::world(&pool).await;
    let user = common::new_user(&pool).await;
    common::add_character(&pool, user, 1002, 2002, None).await;
    common::add_character(&pool, user, 1003, 2002, None).await;
    access::set_enabled(&pool, w.map_id, MemberAccess::On)
        .await
        .unwrap();
    set_access(
        &pool,
        w.owner,
        SetAccess {
            map_id: w.map_id,
            subject_type: SubjectType::Character,
            subject_id: 1003,
            role: Role::Manager,
            expires_at: None,
        },
    )
    .await
    .unwrap();

    let code = access::issue_code(&pool, "9001", "pilot", GUILD)
        .await
        .unwrap();
    access::confirm(&pool, user, &code, Some(&access(DiscordAccessRole::Viewer)))
        .await
        .unwrap();
    assert_eq!(
        role_of(&pool, w.map_id, 1002).await,
        Some(("viewer".into(), Some("discord".into())))
    );
    assert_eq!(
        role_of(&pool, w.map_id, 1003).await,
        Some(("manager".into(), None))
    );

    let state = state_with(&pool, DiscordAccessRole::Viewer);
    let reply = commands::run(&state, &interaction("unlink", Some(GUILD), "9001")).await;
    assert!(reply.contains("Grants set by hand were kept"));
    assert_eq!(role_of(&pool, w.map_id, 1002).await, None);
    assert_eq!(
        role_of(&pool, w.map_id, 1003).await,
        Some(("manager".into(), None))
    );
    assert_eq!(
        wormholesystems::discord::user_for(&pool, "9001").await,
        None
    );
}

#[tokio::test]
async fn a_different_server_and_a_used_code_do_not_grant() {
    let (pool, _db) = common::db::fresh().await;
    let w = common::world(&pool).await;
    let user = common::new_user(&pool).await;
    common::add_character(&pool, user, 1002, 2002, None).await;
    access::set_enabled(&pool, w.map_id, MemberAccess::On)
        .await
        .unwrap();

    let state = state_with(&pool, DiscordAccessRole::Member);
    let elsewhere = commands::run(&state, &interaction("link", Some("200"), "9001")).await;
    assert_eq!(elsewhere, "This server does not grant map access.");
    let direct = commands::run(&state, &interaction("link", None, "9001")).await;
    assert_eq!(direct, "Use /link in the server, not in a direct message.");

    let code = access::issue_code(&pool, "9001", "pilot", "200")
        .await
        .unwrap();
    let err = access::confirm(&pool, user, &code, Some(&access(DiscordAccessRole::Member)))
        .await
        .unwrap_err();
    assert!(matches!(err, ConfirmError::NotFound));
    assert_eq!(role_of(&pool, w.map_id, 1002).await, None);
}

fn state_with(pool: &PgPool, role: DiscordAccessRole) -> AppState {
    let mut state = common::app::state(pool);
    state.discord = Some(Arc::new(discord(role)));
    state
}

/// A stand-in for Discord's guild-member endpoint. Each Discord user id maps to the status
/// and body Discord would send for it.
async fn stub_discord(answers: Vec<(&'static str, u16, serde_json::Value)>) -> String {
    use axum::extract::{Path, State};
    use axum::http::StatusCode;

    type Answers = Arc<Vec<(&'static str, u16, serde_json::Value)>>;

    async fn member(
        State(answers): State<Answers>,
        Path((guild, user)): Path<(String, String)>,
    ) -> (StatusCode, axum::Json<serde_json::Value>) {
        assert_eq!(guild, GUILD);
        let (_, status, body) = answers
            .iter()
            .find(|(id, _, _)| *id == user)
            .cloned()
            .expect("an answer for this user");
        (
            StatusCode::from_u16(status).expect("a status code"),
            axum::Json(body),
        )
    }

    let app = axum::Router::new()
        .route("/guilds/{guild}/members/{user}", axum::routing::get(member))
        .with_state(Arc::new(answers));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind the stub");
    let url = format!(
        "http://{}",
        listener.local_addr().expect("the stub's address")
    );
    tokio::spawn(async move { axum::serve(listener, app).await.expect("serve the stub") });
    url
}

fn gated(role_id: Option<&str>) -> DiscordMapAccess {
    DiscordMapAccess {
        required_role_id: role_id.map(str::to_string),
        ..access(DiscordAccessRole::Member)
    }
}

/// A user with one character holding a Discord grant on the opted-in map, and a second
/// character holding a hand-set grant on it.
async fn linked_user(
    pool: &PgPool,
    map_id: i64,
    owner: wormholesystems::maps::Actor,
    discord_id: &str,
    chars: (i64, i64),
) -> i64 {
    let user = common::new_user(pool).await;
    common::add_character(pool, user, chars.0, 2002, None).await;
    common::add_character(pool, user, chars.1, 2002, None).await;
    set_access(
        pool,
        owner,
        SetAccess {
            map_id,
            subject_type: SubjectType::Character,
            subject_id: chars.1,
            role: Role::Manager,
            expires_at: None,
        },
    )
    .await
    .expect("set the hand grant");
    let code = access::issue_code(pool, discord_id, "pilot", GUILD)
        .await
        .expect("issue a code");
    access::confirm(pool, user, &code, Some(&access(DiscordAccessRole::Member)))
        .await
        .expect("confirm the link");
    assert_eq!(
        role_of(pool, map_id, chars.0).await,
        Some(("member".into(), Some("discord".into())))
    );
    user
}

#[tokio::test]
async fn leaving_the_server_revokes_the_discord_grant_and_keeps_the_hand_one() {
    let (pool, _db) = common::db::fresh().await;
    let w = common::world(&pool).await;
    access::set_enabled(&pool, w.map_id, MemberAccess::On)
        .await
        .unwrap();
    let user = linked_user(&pool, w.map_id, w.owner, "9001", (1002, 1003)).await;

    let api = stub_discord(vec![(
        "9001",
        404,
        serde_json::json!({ "message": "Unknown Member", "code": 10007 }),
    )])
    .await;
    let check = MemberCheck::new(api, "bot-token", &gated(None));
    let outcome = access::recheck(&pool, &check, user).await.unwrap();

    assert_eq!(outcome, Membership::NotMember);
    assert_eq!(role_of(&pool, w.map_id, 1002).await, None);
    assert_eq!(
        role_of(&pool, w.map_id, 1003).await,
        Some(("manager".into(), None))
    );
}

#[tokio::test]
async fn a_discord_error_keeps_the_grant() {
    let (pool, _db) = common::db::fresh().await;
    let w = common::world(&pool).await;
    access::set_enabled(&pool, w.map_id, MemberAccess::On)
        .await
        .unwrap();
    let outage = linked_user(&pool, w.map_id, w.owner, "9001", (1002, 1003)).await;
    let no_guild = linked_user(&pool, w.map_id, w.owner, "9002", (1004, 1005)).await;
    let limited = linked_user(&pool, w.map_id, w.owner, "9003", (1006, 1007)).await;

    let api = stub_discord(vec![
        ("9001", 503, serde_json::json!({ "message": "unavailable" })),
        // The bot is not in the guild: a setup problem, not a member who left.
        (
            "9002",
            404,
            serde_json::json!({ "message": "Unknown Guild", "code": 10004 }),
        ),
        (
            "9003",
            429,
            serde_json::json!({ "message": "rate limited", "retry_after": 1.0 }),
        ),
    ])
    .await;
    let check = MemberCheck::new(api, "bot-token", &gated(None));
    for user in [outage, no_guild, limited] {
        assert_eq!(
            access::recheck(&pool, &check, user).await.unwrap(),
            Membership::Unknown
        );
    }
    for character in [1002, 1004, 1006] {
        assert_eq!(
            role_of(&pool, w.map_id, character).await,
            Some(("member".into(), Some("discord".into())))
        );
    }

    // Nobody listening at all is an outage too.
    let check = MemberCheck::new("http://127.0.0.1:9", "bot-token", &gated(None));
    assert_eq!(
        access::recheck(&pool, &check, outage).await.unwrap(),
        Membership::Unknown
    );
    assert_eq!(
        role_of(&pool, w.map_id, 1002).await,
        Some(("member".into(), Some("discord".into())))
    );
}

#[tokio::test]
async fn a_required_role_that_is_missing_revokes_and_one_that_is_held_keeps() {
    let (pool, _db) = common::db::fresh().await;
    let w = common::world(&pool).await;
    access::set_enabled(&pool, w.map_id, MemberAccess::On)
        .await
        .unwrap();
    let without = linked_user(&pool, w.map_id, w.owner, "9001", (1002, 1003)).await;
    let with = linked_user(&pool, w.map_id, w.owner, "9002", (1004, 1005)).await;

    let api = stub_discord(vec![
        ("9001", 200, serde_json::json!({ "roles": ["300"] })),
        ("9002", 200, serde_json::json!({ "roles": ["300", "400"] })),
    ])
    .await;
    let check = MemberCheck::new(api, "bot-token", &gated(Some("400")));
    access::recheck_all(&pool, &check, std::time::Duration::ZERO)
        .await
        .unwrap();

    assert_eq!(role_of(&pool, w.map_id, 1002).await, None);
    assert_eq!(
        role_of(&pool, w.map_id, 1003).await,
        Some(("manager".into(), None))
    );
    assert_eq!(
        role_of(&pool, w.map_id, 1004).await,
        Some(("member".into(), Some("discord".into())))
    );
    assert_eq!(
        access::recheck(&pool, &check, without).await.unwrap(),
        Membership::Unknown,
        "nothing left to revoke, so Discord is not asked again"
    );
    assert_eq!(
        access::recheck(&pool, &check, with).await.unwrap(),
        Membership::Member
    );
}

#[tokio::test]
async fn a_member_without_a_required_role_keeps_access() {
    let (pool, _db) = common::db::fresh().await;
    let w = common::world(&pool).await;
    access::set_enabled(&pool, w.map_id, MemberAccess::On)
        .await
        .unwrap();
    let user = linked_user(&pool, w.map_id, w.owner, "9001", (1002, 1003)).await;

    let api = stub_discord(vec![("9001", 200, serde_json::json!({ "roles": [] }))]).await;
    let check = MemberCheck::new(api, "bot-token", &gated(None));
    assert_eq!(
        access::recheck(&pool, &check, user).await.unwrap(),
        Membership::Member
    );
    assert_eq!(
        role_of(&pool, w.map_id, 1002).await,
        Some(("member".into(), Some("discord".into())))
    );
}
