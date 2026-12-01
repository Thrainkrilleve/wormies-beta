//! `/link` grants the configured role from Discord membership, and only on maps that
//! opted in. A grant set by hand wins, and unlinking removes only the derived rows.

use std::sync::Arc;

use crate::common;

use sqlx::PgPool;
use wormholesystems::app::AppState;
use wormholesystems::config::{DiscordAccessRole, DiscordConfig, DiscordMapAccess};
use wormholesystems::discord::DiscordUser;
use wormholesystems::discord::access::{self, ConfirmError, MemberAccess};
use wormholesystems::discord::commands;
use wormholesystems::discord::interactions::{CommandData, Interaction, Member};
use wormholesystems::maps::access::{SetAccess, set_access};
use wormholesystems::maps::{Role, SubjectType};

const GUILD: &str = "100";

fn access(role: DiscordAccessRole) -> DiscordMapAccess {
    DiscordMapAccess {
        guild_id: GUILD.into(),
        role,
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
