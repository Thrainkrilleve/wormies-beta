//! Two-tier character-status polling, see
//! [processes.md](../../docs/processes.md#character-status-polling).
//!
//! Tier 1 polls online state every 60s for the characters in `polled_characters`: those of
//! a user with the app open, or who shares their movements on a map, open or not. Tier 2
//! polls location and ship for the online ones every 5s. Both are bounded by a [`Semaphore`] so we
//! stay within ESI's error limit and fit each tier's time budget. A poll that observes an
//! actual change pings its user's private channel so their UI refetches, and the maps that
//! user shares their position with hear about it once the tick is over: once per map, however
//! many of the pilots on it changed.
//!
//! Each tier awaits its whole batch before the next tick, so one poll that never returns
//! would stop that tier for the life of the process. Every poll runs under
//! [`POLL_TIMEOUT`] for that reason, and failures are counted and logged once per tick:
//! as a warning, since ESI has bad minutes and the next tick retries, and as an error only
//! once a tier has failed on every tick for [`FAILING_FOR`].
//!
//! Tokens come from a [`TokenCache`], so a poll touches the database only to write what
//! actually changed. Most polls see nothing new and write nothing.

use std::collections::HashSet;
use std::future::Future;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use sqlx::PgPool;
use tokio::sync::{Semaphore, SemaphorePermit};
use tokio::task::JoinSet;
use tokio::time::timeout;

use crate::background::{Streak, spawn_every};
use crate::db::PgTokenStore;
use crate::esi::scopes::Scope;
use crate::esi::{EsiClient, EsiError, Result as EsiResult, Sso, Token, TokenCache, TokenStore};
use crate::pilots::structures::{self, wait};
use crate::realtime::{MapEvent, MapHub, UserEvent, UserHub};
use crate::server_status::ServerWatch;
use crate::structures::{is_named, store as store_structure};

/// Max ESI requests in flight per tick, the one tuning knob. Raise to fit more characters
/// in the 5s tier-2 budget; lower to stay further under ESI's error limit.
const CONCURRENCY: usize = 32;

/// The longest one character's poll may take, token refresh included, before it is dropped
/// and counted as failed. The next tick retries it.
const POLL_TIMEOUT: Duration = Duration::from_secs(20);

/// How long a tier may fail on every tick before it is an error rather than a warning.
const FAILING_FOR: Duration = Duration::from_mins(15);

/// How long pilots may be active with not one of their characters holding a usable token
/// before that is said. Nobody is tracked then, and no poll fails to say so.
const UNTRACKABLE_FOR: Duration = Duration::from_mins(10);

/// A poll's outcome. A missing scope is not a failure: that field is simply not tracked.
type Poll = Result<(), String>;

/// A character due for polling, with the user to notify.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Due {
    pub character_id: i64,
    pub user_id: i64,
}

/// What both tiers share.
struct Poller {
    pool: PgPool,
    sso: Arc<Sso>,
    esi: EsiClient,
    users: UserHub,
    store: PgTokenStore,
    tokens: Arc<TokenCache>,
    /// Which docked pilots' structures to leave alone for now.
    structures: structures::Backoff,
    /// The poller's share of the pool. [`CONCURRENCY`] polls can be in flight and each
    /// ends in a write, while the API, websockets and killmail ingest draw on the same
    /// connections; without a cap of its own a busy tick could take all of them.
    db: Semaphore,
    tier_one_failing: Streak,
    tier_two_failing: Streak,
    /// Tier-1 polls this tick that had a token with the online scope.
    trackable: AtomicUsize,
    untrackable: Streak,
    /// Characters whose location has been read since they last logged in (or since this
    /// process started). One missing is a first sighting, which puts the wormhole they are
    /// in on their maps.
    seen: Mutex<HashSet<i64>>,
}

impl Poller {
    /// Wait for one of the poller's connections. Held across one statement or one short
    /// run of them, never while waiting on ESI, and never while waiting for another. A
    /// tier-2 poll's location and ship halves run side by side and may hold one each.
    async fn db(&self) -> SemaphorePermit<'_> {
        self.db.acquire().await.expect("semaphore open")
    }

    /// The character's token, loaded once per poll and checked for each field's scope.
    /// `None` when EVE has refused it: that is said once where it is found out, and the
    /// character drops out of the polled set until it logs in again.
    async fn token(&self, character_id: i64, wanted: &[Scope]) -> Result<Option<Token>, String> {
        match self
            .tokens
            .token(&self.sso, &Throttled(self), character_id, wanted)
            .await
        {
            Ok(token) => Ok(Some(token)),
            Err(EsiError::TokenRejected) => Ok(None),
            Err(err) => Err(err.to_string()),
        }
    }
}

/// The token store, inside the poller's share of the pool.
struct Throttled<'a>(&'a Poller);

impl TokenStore for Throttled<'_> {
    async fn load(&self, character_id: i64) -> EsiResult<Option<Token>> {
        let _db = self.0.db().await;
        self.0.store.load(character_id).await
    }

    async fn save(&self, character_id: i64, token: &Token) -> EsiResult<()> {
        let _db = self.0.db().await;
        self.0.store.save(character_id, token).await
    }

    async fn reject(&self, character_id: i64) -> EsiResult<bool> {
        let _db = self.0.db().await;
        self.0.store.reject(character_id).await
    }
}

/// Spawn the polling loops. Returns immediately; the loops run for the process lifetime.
pub fn start(
    pool: PgPool,
    sso: Arc<Sso>,
    tokens: Arc<TokenCache>,
    esi: EsiClient,
    users: UserHub,
    server: ServerWatch,
) {
    // Half the pool, leaving the rest to requests and the other background work.
    let db = (usize::try_from(pool.options().get_max_connections()).expect("u32 fits in usize")
        / 2)
    .max(1);
    let poller = Arc::new(Poller {
        store: PgTokenStore::new(pool.clone()),
        pool,
        sso,
        esi,
        users,
        tokens,
        structures: structures::Backoff::default(),
        db: Semaphore::new(db),
        tier_one_failing: Streak::new(FAILING_FOR),
        tier_two_failing: Streak::new(FAILING_FOR),
        trackable: AtomicUsize::new(0),
        untrackable: Streak::new(UNTRACKABLE_FOR),
        seen: Mutex::new(HashSet::new()),
    });
    let (one, one_server) = (Arc::clone(&poller), server.clone());
    spawn_every("tracking tier-1", Duration::from_secs(60), move || {
        tier_one(Arc::clone(&one), one_server.clone())
    });
    spawn_every("tracking tier-2", Duration::from_secs(5), move || {
        tier_two(Arc::clone(&poller), server.clone())
    });
}

/// Tier 1: online state, every 60s, for every character of an active user.
async fn tier_one(poller: Arc<Poller>, server: ServerWatch) -> Result<(), sqlx::Error> {
    // First let go of whoever dropped out of polling, server up or not.
    let gone = {
        let _db = poller.db().await;
        mark_unpolled_offline(&poller.pool).await?
    };
    let changed = Changed::default();
    for d in &gone {
        changed.add(&poller, *d);
    }

    // Nobody can be online while the server is not, and every call would fail against the
    // error limit. See [`crate::server_status`].
    let outcome = if server.should_poll() {
        poll_online_all(&poller, &changed).await
    } else {
        skipped_offline("tier-1");
        Ok(())
    };
    // Whoever went offline above is announced even when the polls could not run.
    changed.announce(&poller).await;
    outcome
}

async fn poll_online_all(poller: &Arc<Poller>, changed: &Changed) -> Result<(), sqlx::Error> {
    let due = active_characters(&poller.pool).await?;
    // Everyone tier 2 polls is in this set too, so this is where tokens for characters that
    // dropped out of polling are let go.
    let ids: HashSet<i64> = due.iter().map(|d| d.character_id).collect();
    poller.tokens.retain(|id| ids.contains(&id));
    poller.trackable.store(0, Ordering::Relaxed);
    run_polls("tier-1", &poller.tier_one_failing, &due, |d| {
        poll_online(Arc::clone(poller), d, changed.clone())
    })
    .await;
    note_trackable(poller, due.len());
    Ok(())
}

/// Say so when pilots are active but none of their characters can be tracked: every token
/// refused, missing a scope, or not lent by Alliance Auth. Each of those skips quietly.
fn note_trackable(poller: &Poller, active: usize) {
    if active == 0 || poller.trackable.load(Ordering::Relaxed) > 0 {
        poller.untrackable.record_success();
        return;
    }
    if poller.untrackable.record_failure(Instant::now()) {
        tracing::warn!(
            characters = active,
            "tracking: pilots are active, but for {} minutes none of their characters has had a token with the online scope, so nobody is being tracked",
            UNTRACKABLE_FOR.as_secs() / 60
        );
    }
}

/// Tier 2: location + ship, every 5s, for currently-online characters of active users.
async fn tier_two(poller: Arc<Poller>, server: ServerWatch) -> Result<(), sqlx::Error> {
    if !server.should_poll() {
        skipped_offline("tier-2");
        return Ok(());
    }
    let due = online_characters(&poller.pool).await?;
    let changed = Changed::default();
    run_polls("tier-2", &poller.tier_two_failing, &due, |d| {
        poll_location_ship(Arc::clone(&poller), d, changed.clone())
    })
    .await;
    changed.announce(&poller).await;
    Ok(())
}

/// The users whose pilots changed during one tick. Each is pinged on their own channel as
/// soon as it happens; their maps hear once the tick is over, so ten pilots jumping
/// together on one map send it one event rather than ten.
#[derive(Clone, Default)]
struct Changed(Arc<Mutex<HashSet<i64>>>);

impl Changed {
    fn add(&self, poller: &Poller, due: Due) {
        poller.users.publish(
            due.user_id,
            UserEvent::CharacterStatusChanged {
                character_id: due.character_id,
            },
        );
        self.0
            .lock()
            .expect("changed users lock")
            .insert(due.user_id);
    }

    async fn announce(&self, poller: &Poller) {
        let users: Vec<i64> = std::mem::take(&mut *self.0.lock().expect("changed users lock"))
            .into_iter()
            .collect();
        if users.is_empty() {
            return;
        }
        let _db = poller.db().await;
        if let Err(err) = announce_presence(&poller.pool, crate::realtime::hub(), &users).await {
            tracing::warn!("could not announce pilot changes: {err}");
        }
    }
}

/// A tick that did nothing because Tranquility is not up.
fn skipped_offline(tier: &'static str) {
    metrics::counter!("ws_tracking_ticks_skipped_total", "tier" => tier, "reason" => "server_offline")
        .increment(1);
}

/// The characters in `polled_characters` (the tier-1 set): a token EVE has not refused, and
/// a user with the app open or sharing their movements on some map.
async fn active_characters(pool: &PgPool) -> Result<Vec<Due>, sqlx::Error> {
    let rows = sqlx::query!(
        r#"select character_id as "character_id!", user_id as "user_id!"
             from polled_characters"#
    )
    .fetch_all(pool)
    .await?
    .into_iter()
    .map(|r| Due {
        character_id: r.character_id,
        user_id: r.user_id,
    })
    .collect();
    Ok(rows)
}

/// [`active_characters`], restricted to those currently flagged online (the tier-2 set).
async fn online_characters(pool: &PgPool) -> Result<Vec<Due>, sqlx::Error> {
    let rows = sqlx::query!(
        r#"select p.character_id as "character_id!", p.user_id as "user_id!"
             from polled_characters p
             join character_status s on s.character_id = p.character_id
             where s.online"#
    )
    .fetch_all(pool)
    .await?
    .into_iter()
    .map(|r| Due {
        character_id: r.character_id,
        user_id: r.user_id,
    })
    .collect();
    Ok(rows)
}

/// Mark offline every character still flagged online that the poller no longer asks about:
/// its user has closed the app and shares their movements on no map, or EVE refused its
/// token. Nobody would ever see them log off otherwise, and they would stay on every map
/// where they last were.
///
/// Returns the characters it flipped, with their users, so they can be told.
pub async fn mark_unpolled_offline(pool: &PgPool) -> Result<Vec<Due>, sqlx::Error> {
    let rows = sqlx::query!(
        r#"update character_status s
           set online = false, last_online_at = now(), updated_at = now()
           from characters c
           where c.id = s.character_id and s.online
             and not exists (select 1 from polled_characters p
                             where p.character_id = c.id)
           returning s.character_id, c.user_id as "user_id!""#
    )
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| Due {
            character_id: r.character_id,
            user_id: r.user_id,
        })
        .collect())
}

/// Run `f` over every item with at most `concurrency` in flight; await the whole batch.
pub(crate) async fn run_bounded<T, F, Fut>(items: &[T], concurrency: usize, f: F)
where
    T: Copy + Send + 'static,
    F: Fn(T) -> Fut,
    Fut: Future<Output = ()> + Send + 'static,
{
    let permits = Arc::new(Semaphore::new(concurrency));
    let mut set = JoinSet::new();
    for &item in items {
        // Acquiring before spawning is the backpressure: never more than CONCURRENCY tasks.
        let permit = Arc::clone(&permits)
            .acquire_owned()
            .await
            .expect("semaphore open");
        let fut = f(item);
        set.spawn(async move {
            let _permit = permit;
            fut.await;
        });
    }
    while set.join_next().await.is_some() {}
}

/// [`run_bounded`] for one tier's polls: each under [`POLL_TIMEOUT`], with a single line
/// logged for the tick when any failed, and an error once `streak` says the tier is stuck.
/// The message stays the same from tick to tick, so the reports group as one issue.
async fn run_polls<F, Fut>(tier: &'static str, streak: &Streak, due: &[Due], f: F)
where
    F: Fn(Due) -> Fut,
    Fut: Future<Output = Poll> + Send + 'static,
{
    // How many failed, and the first one's reason as a sample.
    let failed = Arc::new(Mutex::new((0usize, None::<String>)));
    run_bounded(due, CONCURRENCY, |d| {
        let poll = timeout(POLL_TIMEOUT, f(d));
        let failed = Arc::clone(&failed);
        async move {
            let err = match poll.await {
                Ok(Ok(())) => return,
                Ok(Err(err)) => err,
                Err(_) => format!("timed out after {}s", POLL_TIMEOUT.as_secs()),
            };
            let mut failed = failed.lock().expect("poll failures lock");
            failed.0 += 1;
            failed
                .1
                .get_or_insert_with(|| format!("character {}: {err}", d.character_id));
        }
    })
    .await;
    let (count, sample) = std::mem::take(&mut *failed.lock().expect("poll failures lock"));
    let polls = |outcome: &'static str, n: usize| {
        metrics::counter!("ws_tracking_polls_total", "tier" => tier, "outcome" => outcome)
            .increment(u64::try_from(n).expect("usize fits in u64"));
    };
    polls("ok", due.len() - count);
    polls("failed", count);
    let Some(sample) = sample else {
        streak.record_success();
        return;
    };
    if streak.record_failure(Instant::now()) {
        tracing::error!(
            failed = count,
            polls = due.len(),
            sample,
            "tracking {tier}: polls have failed on every tick for {} minutes",
            FAILING_FOR.as_secs() / 60
        );
    } else {
        tracing::warn!(
            failed = count,
            polls = due.len(),
            sample,
            "tracking {tier}: polls failed"
        );
    }
}

/// Poll one character's online state (tier 1). A failure skips the character; the next tick
/// retries.
async fn poll_online(poller: Arc<Poller>, due: Due, changed: Changed) -> Poll {
    let Some(token) = poller.token(due.character_id, &[Scope::ReadOnline]).await? else {
        return Ok(());
    };
    if !token.has_scope(Scope::ReadOnline) {
        return Ok(());
    }
    poller.trackable.fetch_add(1, Ordering::Relaxed);
    let status = poller
        .esi
        .character_online(&token.access_token, due.character_id)
        .await
        .map_err(|err| err.to_string())?;
    // Written only on a transition, which is also when the user is pinged: a row comes
    // back only when one was inserted or actually changed. `last_online_at` moves on both
    // edges, so once offline it says when they were last seen online, to within a tick.
    let flipped = {
        let _db = poller.db().await;
        sqlx::query_scalar!(
            "insert into character_status (character_id, online, last_online_at)
             values ($1, $2, case when $2 then now() else null end)
             on conflict (character_id) do update set
                 online = excluded.online,
                 last_online_at = now(),
                 updated_at = now()
             where character_status.online is distinct from excluded.online
             returning character_id",
            due.character_id,
            status.online,
        )
        .fetch_optional(&poller.pool)
        .await
        .map_err(|err| err.to_string())?
        .is_some()
    };
    if flipped {
        // Logging in or out: the next location read is a first sighting again.
        poller
            .seen
            .lock()
            .expect("seen lock")
            .remove(&due.character_id);
        changed.add(&poller, due);
    }
    Ok(())
}

/// Poll one character's location and ship (tier 2). The two use independent scopes, so a
/// missing one skips just that field, and one failing does not stop the other. They are
/// asked for side by side, since a poll's time is mostly spent waiting on ESI.
async fn poll_location_ship(poller: Arc<Poller>, due: Due, changed: Changed) -> Poll {
    let id = due.character_id;
    let Some(token) = poller
        .token(id, &[Scope::ReadLocation, Scope::ReadShipType])
        .await?
    else {
        return Ok(());
    };
    let location = async {
        if !token.has_scope(Scope::ReadLocation) {
            return (Ok(false), None);
        }
        match poll_location(&poller, &token.access_token, id).await {
            Ok((moved, structure_id)) => (Ok(moved), structure_id),
            Err(err) => (Err(err), None),
        }
    };
    let ship = async {
        if !token.has_scope(Scope::ReadShipType) {
            return Ok(false);
        }
        poll_ship(&poller, &token.access_token, id).await
    };
    let ((location, structure_id), ship) = tokio::join!(location, ship);
    let named = match structure_id {
        Some(structure_id) => name_structure(&poller, id, structure_id).await,
        None => false,
    };

    if matches!(location, Ok(true)) || matches!(ship, Ok(true)) || named {
        changed.add(&poller, due);
    }
    location.and(ship).map(|_| ())
}

/// The location half of tier 2: whether it moved, docked or undocked, and the structure
/// it is docked in, if any.
async fn poll_location(
    poller: &Poller,
    token: &str,
    id: i64,
) -> Result<(bool, Option<i64>), String> {
    let location = poller
        .esi
        .character_location(token, id)
        .await
        .map_err(|err| err.to_string())?;
    // As in tier 1, only a change is written, and a row comes back only for one. No row
    // also covers a character with no status yet: tier 1 creates it.
    let moved = {
        let _db = poller.db().await;
        sqlx::query!(
            r#"with prev as (
                     select solar_system_id from character_status where character_id = $1
                 )
                 update character_status
                 set solar_system_id = $2, station_id = $3, structure_id = $4,
                     updated_at = now()
                 where character_id = $1
                   and (solar_system_id is distinct from $2
                        or station_id is distinct from $3
                        or structure_id is distinct from $4)
                 returning (select solar_system_id from prev) as "prev_solar_system_id?""#,
            id,
            location.solar_system_id,
            location.station_id,
            location.structure_id,
        )
        .fetch_optional(&poller.pool)
        .await
        .map_err(|err| err.to_string())?
    };
    // The first read since they logged in (or since this process started): the system they
    // are in goes on their maps if it is a wormhole none of them has placed yet.
    let first = poller.seen.lock().expect("seen lock").insert(id);
    let Some(moved) = moved else {
        if first {
            map_found(poller, id, location.solar_system_id).await;
        }
        return Ok((false, location.structure_id));
    };

    // A system change is a potential wormhole transit: jump capture must never
    // break polling, so failures are logged and dropped.
    if let Some(prev) = moved.prev_solar_system_id
        && prev != location.solar_system_id
    {
        let _db = poller.db().await;
        if let Err(err) =
            crate::maps::jumps::record_transit(&poller.pool, id, prev, location.solar_system_id)
                .await
        {
            tracing::error!("jump capture failed for character {id}: {err}");
        }
        // After the transit, so the connection this makes claims it. Before the pilot's
        // tabs hear they moved, so an open map finds the jump already drawn.
        if let Err(err) =
            crate::maps::autotrack::map_jump(&poller.pool, id, prev, location.solar_system_id).await
        {
            tracing::error!("mapping a jump failed for character {id}: {err}");
        }
    }
    // After the jump, so a system it placed is not placed again.
    if first {
        map_found(poller, id, location.solar_system_id).await;
    }
    Ok((true, location.structure_id))
}

/// Put the wormhole a pilot was first seen in on their maps. Like jump capture, it must
/// never break polling, so a failure is logged and dropped.
async fn map_found(poller: &Poller, id: i64, solar_system_id: i64) {
    let _db = poller.db().await;
    if let Err(err) = crate::maps::autotrack::map_found(&poller.pool, id, solar_system_id).await {
        tracing::error!("mapping where character {id} was found failed: {err}");
    }
}

/// Name the structure `id` is docked in with their own token, unless it already has a name
/// or was tried too recently. `true` when this named it, so the pilot lists refetch.
async fn name_structure(poller: &Poller, id: i64, structure_id: i64) -> bool {
    if !poller.structures.due(structure_id, id) {
        return false;
    }
    let named = {
        let _db = poller.db().await;
        is_named(&poller.pool, structure_id).await
    };
    match named {
        Ok(true) => {
            poller.structures.wait(structure_id, id, wait::NAMED);
            return false;
        }
        Ok(false) => {}
        Err(err) => {
            tracing::warn!("could not look up structure {structure_id}: {err}");
            poller.structures.wait(structure_id, id, wait::FAILED);
            return false;
        }
    }
    let token = match poller.token(id, &[Scope::ReadStructures]).await {
        Ok(Some(token)) if token.has_scope(Scope::ReadStructures) => token,
        _ => {
            poller
                .structures
                .wait(structure_id, id, wait::NO_PERMISSION);
            return false;
        }
    };
    let structure = match poller
        .esi
        .structure(&token.access_token, structure_id)
        .await
    {
        Ok(structure) => structure,
        Err(EsiError::Api {
            status: 403 | 404, ..
        }) => {
            poller.structures.wait(structure_id, id, wait::REFUSED);
            return false;
        }
        Err(err) => {
            tracing::warn!("could not fetch structure {structure_id}: {err}");
            poller.structures.wait(structure_id, id, wait::FAILED);
            return false;
        }
    };
    let stored = {
        let _db = poller.db().await;
        store_structure(&poller.pool, structure_id, &structure).await
    };
    match stored {
        Ok(()) => {
            poller.structures.wait(structure_id, id, wait::NAMED);
            true
        }
        Err(err) => {
            tracing::warn!("could not store structure {structure_id}: {err}");
            poller.structures.wait(structure_id, id, wait::FAILED);
            false
        }
    }
}

/// The ship half of tier 2. `Ok(true)` when the hull or its name changed.
async fn poll_ship(poller: &Poller, token: &str, id: i64) -> Result<bool, String> {
    let ship = poller
        .esi
        .character_ship(token, id)
        .await
        .map_err(|err| err.to_string())?;
    let _db = poller.db().await;
    let Some(row) = sqlx::query!(
        // The stamp moves only when the hull does, so it answers "how long have they
        // been in this ship" rather than "when did we last poll".
        r#"with prev as (
                 select ship_type_id, ship_name from character_status where character_id = $1
             )
             update character_status
             set ship_type_id = $2, ship_name = $3, ship_item_id = $4,
                 ship_updated_at = case
                     when ship_item_id is distinct from $4 then now()
                     else ship_updated_at
                 end,
                 updated_at = now()
             where character_id = $1
               and (ship_type_id, ship_name, ship_item_id)
                   is distinct from ($2::bigint, $3::text, $4::bigint)
             returning (select ship_type_id from prev) as "prev_ship_type_id?",
                       (select ship_name from prev) as "prev_ship_name?""#,
        id,
        ship.ship_type_id,
        ship.ship_name,
        ship.ship_item_id,
    )
    .fetch_optional(&poller.pool)
    .await
    .map_err(|err| err.to_string())?
    else {
        return Ok(false);
    };
    Ok(row.prev_ship_type_id != Some(ship.ship_type_id)
        || row.prev_ship_name.as_deref() != Some(ship.ship_name.as_str()))
}

/// Tell every map these users share their position with that its pilot list moved, once
/// per map however many of them are on it. The per-user ping only reaches the pilots' own
/// tabs.
pub async fn announce_presence(
    pool: &PgPool,
    hub: &MapHub,
    user_ids: &[i64],
) -> Result<(), sqlx::Error> {
    let map_ids = sqlx::query_scalar!(
        r#"select distinct map_id as "map_id!" from map_user_settings
           where user_id = any($1) and tracking_allowed"#,
        user_ids,
    )
    .fetch_all(pool)
    .await?;
    for map_id in map_ids {
        hub.publish(MapEvent::CharactersChanged { map_id });
    }
    Ok(())
}
