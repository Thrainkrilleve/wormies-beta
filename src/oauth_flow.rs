//! The single-use `state` behind an OAuth handshake, for both the EVE login and linking a
//! Discord account.
//!
//! Each flow is stamped with the kind that started it and only that kind's callback can
//! consume it. Otherwise a state minted for one provider would be accepted by the other's
//! callback, which is exactly the cross-flow confusion the `state` is there to prevent.
//!
//! The state also goes into a cookie on the browser that started the handshake, and the
//! callback only takes it back from that browser. Without that, anyone could start a
//! handshake and hand the provider URL to somebody else, whose character or Discord account
//! would then land on the starter's account (or who would be signed in as the starter).
//!
//! See [`oauth_login_flows`](../docs/database/authentication.md#oauth_login_flows).

use axum_extra::extract::CookieJar;
use axum_extra::extract::cookie::{Cookie, SameSite};
use sqlx::PgPool;
use uuid::Uuid;

use crate::app::CookieSecurity;

/// Which handshake a state belongs to. Stored as the `kind` column.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FlowKind {
    /// Signing in with EVE, or adding a character to the signed-in account.
    EveLogin,
    /// Linking the signed-in account to a Discord account.
    DiscordLink,
    /// Signing in through Alliance Auth.
    AllianceAuth,
}

impl FlowKind {
    fn as_str(self) -> &'static str {
        match self {
            FlowKind::EveLogin => "eve_login",
            FlowKind::DiscordLink => "discord_link",
            FlowKind::AllianceAuth => "allianceauth",
        }
    }

    /// One cookie per kind, so starting a Discord link does not overwrite an EVE login
    /// that is still in flight in another tab.
    fn cookie_name(self) -> &'static str {
        match self {
            FlowKind::EveLogin => "ws_oauth_eve",
            FlowKind::DiscordLink => "ws_oauth_discord",
            FlowKind::AllianceAuth => "ws_oauth_aa",
        }
    }
}

/// The cookie that ties a new handshake's `state` to this browser. Lax, so it still comes
/// along on the provider's top-level redirect back to the callback, and as short-lived as
/// the row it points at.
pub fn browser_cookie(kind: FlowKind, state: &str, security: CookieSecurity) -> Cookie<'static> {
    Cookie::build((kind.cookie_name(), state.to_string()))
        .path("/")
        .http_only(true)
        .same_site(SameSite::Lax)
        .secure(security == CookieSecurity::Https)
        .max_age(time::Duration::minutes(10))
        .build()
}

/// Whether the callback's `state` is the one this browser was handed when it started.
pub fn started_here(jar: &CookieJar, kind: FlowKind, state: &str) -> bool {
    jar.get(kind.cookie_name())
        .is_some_and(|cookie| cookie.value() == state)
}

/// `jar` without the handshake cookie, once the callback has used it.
pub fn clear_cookie(jar: CookieJar, kind: FlowKind) -> CookieJar {
    jar.remove(Cookie::build(kind.cookie_name()).path("/"))
}

/// Whether the browser at a linking callback is still signed in as the user who started
/// the link. The cookie already pins the browser; this also refuses a link that would land
/// on an account the browser has since signed out of or switched away from.
pub async fn signed_in_as(pool: &PgPool, jar: &CookieJar, user_id: i64) -> bool {
    let Some(cookie) = jar.get(crate::session::SESSION_COOKIE) else {
        return false;
    };
    matches!(
        crate::session::actor_for_session(pool, cookie.value()).await,
        Ok(Some(actor)) if actor.user_id == user_id
    )
}

/// What the starting request left for the callback.
#[derive(Debug)]
pub struct Flow {
    pub link_user_id: Option<i64>,
    pub redirect_to: Option<String>,
    /// PKCE verifier, set for Alliance Auth and empty for the flows that do not use it.
    pub code_verifier: Option<String>,
}

/// Record a new handshake and return its `state`, good for ten minutes.
///
/// Anyone who starts a handshake and never comes back leaves a row behind, so the expired
/// ones are cleared here. The table only ever holds handshakes in flight, which keeps this
/// cheap enough to do every time rather than on a schedule.
pub async fn start(
    pool: &PgPool,
    kind: FlowKind,
    link_user_id: Option<i64>,
    redirect_to: Option<&str>,
) -> sqlx::Result<String> {
    start_with_verifier(pool, kind, link_user_id, redirect_to, "").await
}

/// [`start`], remembering a PKCE verifier for the callback. An empty verifier is stored
/// as null, which is what the flows that do not use PKCE want.
pub async fn start_with_verifier(
    pool: &PgPool,
    kind: FlowKind,
    link_user_id: Option<i64>,
    redirect_to: Option<&str>,
    code_verifier: &str,
) -> sqlx::Result<String> {
    sqlx::query!("delete from oauth_login_flows where expires_at <= now()")
        .execute(pool)
        .await?;
    let state = Uuid::new_v4().to_string();
    let verifier = (!code_verifier.is_empty()).then_some(code_verifier);
    sqlx::query!(
        "insert into oauth_login_flows
             (state, kind, link_user_id, redirect_to, code_verifier, expires_at)
         values ($1, $2, $3, $4, $5, now() + interval '10 minutes')",
        state,
        kind.as_str(),
        link_user_id,
        redirect_to,
        verifier,
    )
    .execute(pool)
    .await?;
    Ok(state)
}

/// Consume a `state` for a callback of `kind`. `None` when it is unknown, expired, already
/// used, or was started by the other kind of handshake. A state of the wrong kind is left
/// where it is, so a stray request cannot burn somebody else's login.
pub async fn consume(pool: &PgPool, kind: FlowKind, state: &str) -> sqlx::Result<Option<Flow>> {
    let row = sqlx::query!(
        "delete from oauth_login_flows
         where state = $1 and kind = $2 and expires_at > now()
         returning link_user_id, redirect_to, code_verifier",
        state,
        kind.as_str(),
    )
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|r| Flow {
        link_user_id: r.link_user_id,
        redirect_to: r.redirect_to,
        code_verifier: r.code_verifier,
    }))
}
