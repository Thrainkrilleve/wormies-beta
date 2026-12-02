//! Browser half of an Alliance Auth login.
//!
//! `/auth/login` comes here when Alliance Auth is the provider, so the existing
//! buttons keep working. The callback is always `/auth/allianceauth/callback`.

use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Redirect, Response};
use axum_extra::extract::CookieJar;
use serde::Deserialize;

use super::account;
use super::client::{Client, ClientError};
use crate::app::AppState;
use crate::auth::{self, LoginQuery};
use crate::oauth_flow::{self, FlowKind};
use crate::session;

/// `GET /auth/allianceauth/login`, the plugin's `/auth/allianceauth`, and `/auth/login`
/// while this provider is active.
pub async fn begin(
    State(state): State<AppState>,
    jar: CookieJar,
    Query(query): Query<LoginQuery>,
) -> Response {
    let Some(client) = alliance_client(&state) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    start(&state, client, jar, &query).await
}

pub(crate) async fn start(
    state: &AppState,
    client: &Client,
    jar: CookieJar,
    query: &LoginQuery,
) -> Response {
    let actor = match jar.get(session::SESSION_COOKIE) {
        Some(cookie) => session::actor_for_session(&state.db, cookie.value())
            .await
            .ok()
            .flatten(),
        None => None,
    };
    let link_user_id = if query.link {
        actor.map(|actor| actor.user_id)
    } else {
        None
    };
    let return_to = query.return_to.as_deref().and_then(auth::safe_return_to);
    let verifier = super::client::verifier();
    let csrf = match oauth_flow::start_with_verifier(
        &state.db,
        FlowKind::AllianceAuth,
        link_user_id,
        return_to.as_deref(),
        &verifier,
    )
    .await
    {
        Ok(csrf) => csrf,
        Err(err) => return auth::server_error(err),
    };
    let url = client.authorize_url(&csrf, &verifier);
    let jar = jar.add(oauth_flow::browser_cookie(
        FlowKind::AllianceAuth,
        &csrf,
        state.cookie_security(),
    ));
    (jar, Redirect::to(&url)).into_response()
}

#[derive(Deserialize)]
pub(crate) struct CallbackQuery {
    #[serde(default)]
    code: Option<String>,
    #[serde(default)]
    state: Option<String>,
    #[serde(default)]
    error: Option<String>,
}

impl std::fmt::Debug for CallbackQuery {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CallbackQuery")
            .field("state", &self.state)
            .field("error", &self.error)
            .finish_non_exhaustive()
    }
}

/// `GET /auth/allianceauth/callback`.
pub(crate) async fn callback(
    State(state): State<AppState>,
    jar: CookieJar,
    Query(query): Query<CallbackQuery>,
) -> Response {
    let Some(client) = alliance_client(&state) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let Some(csrf) = query.state.as_deref() else {
        return (StatusCode::BAD_REQUEST, "invalid or expired state").into_response();
    };
    if !oauth_flow::started_here(&jar, FlowKind::AllianceAuth, csrf) {
        return (StatusCode::BAD_REQUEST, "invalid or expired state").into_response();
    }
    let cleared = oauth_flow::clear_cookie(jar.clone(), FlowKind::AllianceAuth);
    (cleared, finish(&state, client, jar, query).await).into_response()
}

async fn finish(
    state: &AppState,
    client: &Client,
    jar: CookieJar,
    query: CallbackQuery,
) -> Response {
    if query.error.is_some() {
        return Redirect::to("/login?refused=1").into_response();
    }
    let Some(code) = query.code.as_deref() else {
        return (StatusCode::BAD_REQUEST, "invalid or expired state").into_response();
    };
    let Some(csrf) = query.state.as_deref() else {
        return (StatusCode::BAD_REQUEST, "invalid or expired state").into_response();
    };
    let flow = match oauth_flow::consume(&state.db, FlowKind::AllianceAuth, csrf).await {
        Ok(Some(flow)) => flow,
        Ok(None) => return (StatusCode::BAD_REQUEST, "invalid or expired state").into_response(),
        Err(err) => return auth::server_error(err),
    };
    if let Some(user_id) = flow.link_user_id
        && !oauth_flow::signed_in_as(&state.db, &jar, user_id).await
    {
        return (
            StatusCode::BAD_REQUEST,
            "characters were being refreshed for an account you are not signed in to",
        )
            .into_response();
    }
    let Some(verifier) = flow.code_verifier.as_deref() else {
        return (StatusCode::BAD_REQUEST, "invalid or expired state").into_response();
    };

    // ALLOWED_AFFILIATION_IDS is not applied. Admission is the permission claim,
    // or a configured Alliance Auth group or state.
    let session = match client.exchange(code, verifier).await {
        Ok(session) => session,
        Err(err) => return upstream(&err),
    };
    if !session.profile.admitted(&client.config) {
        return Redirect::to(auth::refused_destination(flow.link_user_id)).into_response();
    }
    let characters = account::resolve(&state.db, &state.esi, &session.profile).await;
    if characters.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            "Alliance Auth did not name an EVE character for this account",
        )
            .into_response();
    }

    let synced = match account::upsert_account(
        &state.db,
        &session.profile,
        &characters,
        &session.refresh_token,
        flow.link_user_id,
    )
    .await
    {
        Ok(synced) => synced,
        Err(account::AccountError::Mismatch | account::AccountError::NoCharacter) => {
            return (
                StatusCode::BAD_REQUEST,
                "Alliance Auth could not be attached to this account",
            )
                .into_response();
        }
        Err(err) => return auth::server_error(err),
    };
    for character in &characters {
        state.tokens.forget(character.character_id).await;
    }

    let current = jar
        .get(session::SESSION_COOKIE)
        .map(|cookie| cookie.value().to_string());
    let session_id = match session::resume_or_create(
        &state.db,
        current.as_deref(),
        synced.user_id,
        synced.character_id,
    )
    .await
    {
        Ok(id) => id,
        Err(err) => return auth::server_error(err),
    };
    crate::discord::access::recheck_on_sign_in(state, synced.user_id);
    let cookie = auth::session_cookie(session_id, state.cookie_security());
    let destination = flow.redirect_to.unwrap_or_else(|| "/".to_string());
    (jar.add(cookie), Redirect::to(&destination)).into_response()
}

fn alliance_client(state: &AppState) -> Option<&Client> {
    match &state.auth {
        crate::app::AuthMode::AllianceAuth(client) => Some(client),
        crate::app::AuthMode::EveSso => None,
    }
}

fn upstream(err: &ClientError) -> Response {
    tracing::warn!("alliance auth login failed: {err}");
    (
        StatusCode::BAD_GATEWAY,
        "Alliance Auth login did not complete, please try again",
    )
        .into_response()
}
