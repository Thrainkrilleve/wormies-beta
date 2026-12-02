//! Confirming a Discord `/link`, and the per-map switch that lets that grant apply.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use super::extract::{Credentials, acting_on, require_actor, require_role_on_map};
use super::{ApiError, ApiResult};
use crate::app::AppState;
use crate::discord::access::{self, ConfirmError, MemberAccess};
use crate::maps::Role;

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(confirm_link))
        .routes(routes!(member_access))
        .routes(routes!(set_member_access))
}

#[derive(Debug, Deserialize, ts_rs::TS, utoipa::ToSchema)]
#[ts(export)]
pub struct ConfirmDiscordLink {
    pub code: String,
}

#[derive(Debug, Serialize, ts_rs::TS, utoipa::ToSchema)]
#[ts(export)]
pub struct DiscordLinkResult {
    /// Character grants written or refreshed. A grant set by hand is not one of them.
    pub grants: i64,
    /// The maps that grant access from Discord, for the page to open after linking.
    pub maps: Vec<DiscordAccessMap>,
}

#[derive(Debug, Serialize, ts_rs::TS, utoipa::ToSchema)]
#[ts(export)]
pub struct DiscordAccessMap {
    pub id: i64,
    pub name: String,
}

/// `POST /api/discord-access/confirm`. Signed in. Uses the one-time code from `/link`.
#[utoipa::path(
    post,
    path = "/api/discord-access/confirm",
    tag = "identity",
    request_body = ConfirmDiscordLink,
    responses(
        (status = 200, body = DiscordLinkResult, description = "OK"),
        (status = 400, body = super::ErrorBody, description = "Discord map access is not configured"),
        (status = 401, body = super::ErrorBody, description = "Nobody is signed in"),
        (status = 404, body = super::ErrorBody, description = "The code is unknown, used, or expired"),
        (status = 409, body = super::ErrorBody, description = "That Discord account belongs to someone else"),
    ),
)]
pub async fn confirm_link(
    State(state): State<AppState>,
    creds: Credentials,
    Json(body): Json<ConfirmDiscordLink>,
) -> ApiResult<DiscordLinkResult> {
    let actor = require_actor(&state.db, &creds).await?;
    let access = state
        .discord
        .as_ref()
        .and_then(|discord| discord.access.as_ref());
    match access::confirm(&state.db, actor.user_id, &body.code, access).await {
        Ok(grants) => {
            crate::discord::nickname::sync_later(&state, actor.user_id);
            let maps = access::enabled_maps(&state.db)
                .await
                .map_err(|message| ApiError {
                    status: StatusCode::INTERNAL_SERVER_ERROR,
                    message,
                })?
                .into_iter()
                .map(|(id, name)| DiscordAccessMap { id, name })
                .collect();
            Ok(Json(DiscordLinkResult {
                grants: i64::try_from(grants).unwrap_or(i64::MAX),
                maps,
            }))
        }
        Err(ConfirmError::Unavailable) => Err(ApiError {
            status: StatusCode::BAD_REQUEST,
            message: "Discord map access is not configured".into(),
        }),
        Err(ConfirmError::NotFound) => Err(ApiError {
            status: StatusCode::NOT_FOUND,
            message: "that link has expired".into(),
        }),
        Err(ConfirmError::Conflict) => Err(ApiError {
            status: StatusCode::CONFLICT,
            message: "that Discord account is already linked to someone else".into(),
        }),
        Err(ConfirmError::Failed(message)) => Err(ApiError {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            message,
        }),
    }
}

#[derive(Debug, Serialize, ts_rs::TS, utoipa::ToSchema)]
#[ts(export)]
pub struct DiscordMemberAccess {
    pub enabled: bool,
}

/// `GET /api/maps/{id}/discord-access`. Manager+.
#[utoipa::path(
    get,
    path = "/api/maps/{id}/discord-access",
    tag = "access",
    params(("id" = i64, Path, description = "The map")),
    responses((status = 200, body = DiscordMemberAccess, description = "OK")),
)]
pub async fn member_access(
    State(state): State<AppState>,
    creds: Credentials,
    Path(map_id): Path<i64>,
) -> ApiResult<DiscordMemberAccess> {
    require_role_on_map(&state, &creds, map_id, Role::Manager).await?;
    let enabled = access::is_enabled(&state.db, map_id)
        .await
        .map_err(failed)?;
    Ok(Json(DiscordMemberAccess { enabled }))
}

#[derive(Debug, Deserialize, ts_rs::TS, utoipa::ToSchema)]
#[ts(export)]
pub struct SetDiscordMemberAccess {
    pub map_id: i64,
    pub enabled: bool,
}

/// `POST /api/maps/{id}/discord-access`. Manager+. Off by default.
#[utoipa::path(
    post,
    path = "/api/maps/{id}/discord-access",
    tag = "access",
    params(("id" = i64, Path, description = "The map")),
    request_body = SetDiscordMemberAccess,
    responses(
        (status = 200, body = DiscordMemberAccess, description = "OK"),
        super::MapWriteErrors,
    ),
)]
pub async fn set_member_access(
    State(state): State<AppState>,
    creds: Credentials,
    Path(map_id): Path<i64>,
    Json(body): Json<SetDiscordMemberAccess>,
) -> ApiResult<DiscordMemberAccess> {
    acting_on(&state.db, &creds, map_id, body.map_id).await?;
    require_role_on_map(&state, &creds, map_id, Role::Manager).await?;
    access::set_enabled(
        &state.db,
        map_id,
        if body.enabled {
            MemberAccess::On
        } else {
            MemberAccess::Off
        },
    )
    .await
    .map_err(failed)?;
    Ok(Json(DiscordMemberAccess {
        enabled: body.enabled,
    }))
}

fn failed(message: String) -> ApiError {
    ApiError {
        status: StatusCode::INTERNAL_SERVER_ERROR,
        message,
    }
}
