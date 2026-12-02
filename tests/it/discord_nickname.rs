//! Linked members' nicknames come from their main character, as in the Laravel build: the
//! preferred one, else the first. A nickname that already reads right is not written again,
//! unlinking clears it, and an instance with the sync off never touches it.

use std::sync::{Arc, Mutex};

use crate::common;

use sqlx::PgPool;
use wormholesystems::config::{DiscordAccessRole, DiscordMapAccess};
use wormholesystems::discord::access::MemberCheck;
use wormholesystems::discord::nickname;

const GUILD: &str = "100";
const MEMBER: &str = "9001";

fn syncing() -> DiscordMapAccess {
    DiscordMapAccess {
        guild_id: GUILD.into(),
        role: DiscordAccessRole::Member,
        required_role_id: None,
        nickname_sync: true,
    }
}

fn not_syncing() -> DiscordMapAccess {
    DiscordMapAccess {
        nickname_sync: false,
        ..syncing()
    }
}

/// The nicknames the stub was asked to set, in order. `None` is a clear.
type Patches = Arc<Mutex<Vec<Option<String>>>>;

/// Discord's guild-member endpoint for one member whose nickname is `current`: answers
/// reads with it, and records each change.
async fn stub_discord(current: Option<&str>) -> (String, Patches) {
    use axum::extract::{Path, State};

    #[derive(Clone)]
    struct Stub {
        nick: Arc<Mutex<Option<String>>>,
        patches: Patches,
    }

    async fn read(
        State(stub): State<Stub>,
        Path((guild, user)): Path<(String, String)>,
    ) -> axum::Json<serde_json::Value> {
        assert_eq!((guild.as_str(), user.as_str()), (GUILD, MEMBER));
        let nick = stub.nick.lock().expect("stub lock").clone();
        axum::Json(serde_json::json!({ "nick": nick, "roles": [] }))
    }

    async fn change(
        State(stub): State<Stub>,
        Path((guild, user)): Path<(String, String)>,
        axum::Json(body): axum::Json<serde_json::Value>,
    ) -> axum::Json<serde_json::Value> {
        assert_eq!((guild.as_str(), user.as_str()), (GUILD, MEMBER));
        let nick = body["nick"].as_str().map(str::to_string);
        stub.patches.lock().expect("stub lock").push(nick.clone());
        *stub.nick.lock().expect("stub lock") = nick;
        axum::Json(serde_json::json!({}))
    }

    let patches = Patches::default();
    let stub = Stub {
        nick: Arc::new(Mutex::new(current.map(str::to_string))),
        patches: Arc::clone(&patches),
    };
    let app = axum::Router::new()
        .route(
            "/guilds/{guild}/members/{user}",
            axum::routing::get(read).patch(change),
        )
        .with_state(stub);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind the stub");
    let url = format!(
        "http://{}",
        listener.local_addr().expect("the stub's address")
    );
    tokio::spawn(async move { axum::serve(listener, app).await.expect("serve the stub") });
    (url, patches)
}

/// A user with two characters in corp 2002 (alliance 3002), linked to `MEMBER`.
async fn linked(pool: &PgPool) -> i64 {
    let user = common::new_user(pool).await;
    common::add_character(pool, user, 1002, 2002, Some(3002)).await;
    common::add_character(pool, user, 1003, 2002, Some(3002)).await;
    sqlx::query("insert into discord_accounts (user_id, discord_user_id, username) values ($1, $2, 'pilot')")
        .bind(user)
        .bind(MEMBER)
        .execute(pool)
        .await
        .expect("link discord");
    user
}

async fn prefer(pool: &PgPool, user: i64, character: i64) {
    assert!(
        wormholesystems::session::set_preferred_character(pool, user, character)
            .await
            .expect("set preferred")
    );
}

fn patches(p: &Patches) -> Vec<Option<String>> {
    p.lock().expect("stub lock").clone()
}

#[tokio::test]
async fn the_preferred_character_names_the_member() {
    let (pool, _db) = common::db::fresh().await;
    let user = linked(&pool).await;
    prefer(&pool, user, 1003).await;
    let (api, changes) = stub_discord(Some("someone else")).await;
    let check = MemberCheck::new(api, "bot-token", &syncing());

    nickname::sync(&pool, &check, user).await.unwrap();

    assert_eq!(
        patches(&changes),
        vec![Some("[ALLY] [CORP] Char 1003".into())]
    );
}

#[tokio::test]
async fn with_none_preferred_the_first_character_names_them() {
    let (pool, _db) = common::db::fresh().await;
    let user = linked(&pool).await;
    sqlx::query("update characters set is_preferred = false where user_id = $1")
        .bind(user)
        .execute(&pool)
        .await
        .unwrap();

    assert_eq!(
        nickname::nickname_for(&pool, user)
            .await
            .unwrap()
            .as_deref(),
        Some("[ALLY] [CORP] Char 1002")
    );
}

#[tokio::test]
async fn a_nickname_that_reads_right_is_left_alone() {
    let (pool, _db) = common::db::fresh().await;
    let user = linked(&pool).await;
    prefer(&pool, user, 1002).await;
    let (api, changes) = stub_discord(Some("[ALLY] [CORP] Char 1002")).await;
    let check = MemberCheck::new(api, "bot-token", &syncing());

    nickname::sync(&pool, &check, user).await.unwrap();
    nickname::sync_all(&pool, &check, std::time::Duration::ZERO)
        .await
        .unwrap();

    assert_eq!(patches(&changes), Vec::<Option<String>>::new());
}

#[tokio::test]
async fn unlinking_clears_the_nickname() {
    let (pool, _db) = common::db::fresh().await;
    let user = linked(&pool).await;
    let (api, changes) = stub_discord(Some("[ALLY] [CORP] Char 1002")).await;
    let check = MemberCheck::new(api, "bot-token", &syncing());

    let unlinked = wormholesystems::discord::link::unlink(&pool, user).await;
    assert_eq!(unlinked.as_deref(), Some(MEMBER));
    nickname::clear(&check, user, MEMBER).await;

    assert_eq!(patches(&changes), vec![None]);
}

#[tokio::test]
async fn with_the_sync_off_nothing_is_touched() {
    let (pool, _db) = common::db::fresh().await;
    let user = linked(&pool).await;
    let (api, changes) = stub_discord(Some("their own")).await;
    let check = MemberCheck::new(api, "bot-token", &not_syncing());

    nickname::sync(&pool, &check, user).await.unwrap();
    nickname::sync_all(&pool, &check, std::time::Duration::ZERO)
        .await
        .unwrap();
    nickname::clear(&check, user, MEMBER).await;

    assert_eq!(patches(&changes), Vec::<Option<String>>::new());
}
