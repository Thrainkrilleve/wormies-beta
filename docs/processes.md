# Background Processes

Scheduled / background work the server runs outside of request handling. One section
per job: its purpose, triggers, and the data it touches.

## Alliance Auth membership

When sign-in is Alliance Auth (`docs/allianceauth.md`), each account's groups and state
are stored at login and refreshed on `AA_MEMBERSHIP_REFRESH_SECS` (hourly by default),
the same shape as the affiliation refresh. The pass spends the stored OIDC refresh token
on userinfo and writes a rotated refresh token back before it touches membership. The
access token from that call is not kept. A refused refresh leaves the last membership in
place. A userinfo that no longer passes the permission gate ends that account's sessions.

## Affiliation refresh

Keeps each [`characters`](./database/authentication.md#characters) row's
`corporation_id` / `alliance_id` current. This matters because those fields **drive
[access](./database/access.md)**: a map can grant access to a whole corporation or
alliance, so when a character's affiliation changes, what maps they can reach must
change too. Both triggers use the bulk
[character affiliation](./esi/characters-affiliation.md) endpoint.

### On authentication

When a character signs in, or is added to an account, the login fetches that
character's affiliation and stores its corp/alliance **before** opening the session. So
someone who just left a corporation can't get in on stale data at login. The account's
other characters are left to the periodic job.

### Periodic (the background job)

Users who don't log in would otherwise keep stale affiliations indefinitely, so a
background loop (`affiliation::start`) refetches the affiliations of **all** characters
assigned to users, hourly, skipping a tick while Tranquility is down:

- Batch every character id through `POST /characters/affiliation` (≤ 1000 ids per
  call), update `corporation_id` / `alliance_id`, and bump `updated_at`.
- Corporations and alliances not seen before are fetched first (`entities::ensure`),
  since the columns are foreign keys to them. One that cannot be fetched is stored as
  `null` until the next run: less access for an hour, never more.
- A character that has left its corporation/alliance stops matching that corp/alliance
  `map_access` grant on the next run → **access is lost within one refresh interval.**
- A batch ESI refuses is skipped and retried next run; the rest of the run goes on.

**Why every account character, not just the active ones.** A session is not the only
way access is used: personal access tokens, the Discord bot and alerts all act for a
user with no session open. The bulk endpoint makes the whole set cheap, one public call
per thousand characters. Characters only named from killmails (no `user_id`) are left
out: no access hangs on them.

**Why hourly.** ESI caches an affiliation for an hour, so asking more often returns the
same answer. Worst case, someone who leaves a corp keeps its maps for about two hours:
ESI's cache, then our next run.

**Invariants & expected behaviour**

- After a run, every account character's stored corp/alliance equals what ESI reports
  (or `null` for an organisation that could not be named).
- A character no longer in a granted corporation/alliance loses that
  affiliation-derived access at the next run — bounded staleness equals the interval.
- **Direct character-id grants are unaffected** by affiliation changes; they persist
  until explicitly removed.
- Map WebSockets check access when they connect, again whenever the map's grants or
  sharing change, and once a minute besides, so an open map that lost its access is
  closed (code `4403`) within a minute of the refresh that took it away.

## Character status polling

Keeps [`character_status`](./database/tracking.md#character_status) live for characters
whose user is using the app or shares their movements on a map, without burning ESI calls
on everyone else or on offline characters. A **two-tier** poll.

**Eligibility — the `polled_characters` view.** A character with a token EVE has not
refused is polled when its user has interacted with the app **within the last 5 minutes**
([`users.last_active_at`](./database/authentication.md#users)), **or** shares their
movements (`tracking_allowed`) on a map where they are a member or better. The second
keeps tracking going with every tab closed, so the map builds itself from the poll (see
[jumps from the poll](./database/tracking.md#jumps-go-on-the-map-from-the-poll)). This
is a departure from the Laravel build, which polled only while a tab was open. A user
who is idle and shares nowhere has *all* polling for their characters stop.

**Tier 1 — online state, every 60 s.** For each eligible character, call
[`GET …/online`](./esi/character-online.md) (`esi-location.read_online.v1`) and update
`online` / `last_online_at`.

**Tier 2 — location + ship, every 5 s.** *Only for characters currently online*, call
[`GET …/location`](./esi/character-location.md) and
[`GET …/ship`](./esi/character-ship.md), updating `solar_system_id` +
station/structure (→ derived `is_docked`) and the `ship_*` fields. A pilot docked in a
structure that has no fresh name is named with their own token, if it carries the optional
`esi-universe.read_structures.v1` (see [structure names](#structure-names)).

**Transitions**

- A character seen **offline** in Tier 1 drops out of Tier 2 until it is online again.
- A character that comes **online** in Tier 1 enters Tier 2 on the next 5 s tick.
- A user that goes **idle** (>5 min) and shares their movements on no map removes all
  their characters from both tiers.
- Every Tier 1 tick first marks **offline** each character still flagged online that is
  no longer polled (user idle and sharing nowhere, or token refused), and tells its maps.
- The first location read after a character comes online, or after the process starts,
  is a **first sighting**: the wormhole it is in goes on the maps it builds, if missing.

**Invariants & expected behaviour**

- A character is in Tier 2 **iff** it is online *and* in `polled_characters`.
- An offline character is never polled for location/ship.
- An idle user who shares nowhere has no characters polled at all (neither tier).
- Each poll needs the matching scope (online / location / ship); a missing scope skips
  that field, which stays `null` (see [scopes](./database/authentication.md#esi_scopes)).
- Cadences track ESI's cache windows — honour each response's cache-expiry / `ETag`
  rather than re-requesting inside a cached window (see [ESI](./esi/README.md)).
- A poll loads the character's token once for all its fields, from an in-memory cache
  that goes back to the database only to refresh it (or, once a minute at most, to look
  for a scope it lacks). Waypoints and the structure sync use the same cache, so
  refreshes of one character's token never run side by side.
- Tier 2 asks for location and ship side by side.
- A change pings its user at once. Their maps hear once the tick is over, one event per
  map however many of its pilots changed.
- A refresh EVE answers with `invalid_grant` marks the token rejected, logged once at
  warn. The character drops out of both tiers until it logs in again, and the characters
  page asks it to.
- Only changes are written. The poller holds at most half the database pool, so a busy
  tick cannot starve requests.
- Neither tier polls while Tranquility is down, nor from 11:00 to 11:05 UTC, when ESI
  starts failing before `/status` says so.
- A tick with failed polls logs one warning. Only a tier that has failed on every tick
  for 15 minutes logs an error, once.

## Sovereignty refresh

Keeps [`system_sovereignty`](./database/universe.md#system_sovereignty) current — who
holds each K-space system — for display on the map.

- Periodically pull [`GET /sovereignty/systems`](./esi/sovereignty-systems.md) (public,
  whole-of-New-Eden in one call) and upsert one row per claimed system: alliance +
  corporation, or faction; clear systems that became unclaimed.
- Sovereignty changes slowly relative to presence, so this runs on a coarse cadence
  (not the per-second tier of status polling).

**Invariants & expected behaviour**

- After a run, every system's stored holder equals what ESI reports; flipped systems
  reflect their new owner; unclaimed systems carry no holder.

> **Open — interval.** Refresh cadence for sovereignty (e.g. every few minutes vs.
> hourly) — slower than presence, but how slow?

## Structure names

Names the structures pilots dock in, for the pilots card. Docking itself never waits on a
name: `character_status` holds the raw station/structure ids, and the name is a left join.

- **Public structures, hourly.** List them with `GET /universe/structures` (no token), then
  name up to 1000 per pass with `GET /universe/structures/{id}`, using the token of a random
  character who granted `esi-universe.read_structures.v1`. Never-named ids go first, then
  names older than a week.
- **Private structures, from the poller.** ESI shows one only to characters on its docking
  list, so the pilot docked inside is asked, with their own token. Retried per pilot and
  structure: a minute without the permission (so granting it names the structure promptly),
  a day after a 403/404, five minutes after anything else.
- The permission is optional: never asked for at sign-in, never warned about. It is granted
  from the characters settings page.

**Invariants & expected behaviour**

- A structure ESI refused is stamped and left for a day; a name it already had is kept.
- A pass stops early once ESI says to back off; the rest waits for the next pass.
- An owner corporation or type we do not have is left out of the row, never fails it.

## Connection life-cycle

Wormholes die on a clock, and a chain nobody is flying is not re-scanned. One loop, every
10 minutes, does what a pilot would: marks the holes that must be running out, and drops
the ones that cannot still be there. Both go through the command layer as the system
actor, so each change is an audit entry in the map's history (never an undo step) and
open maps refetch it like any edit. Mirrors legacy's `CheckConnectionAge` and the
connection half of its `DeleteOldSignatures`.

### Ageing

For every wormhole edge not already `critical`, the mark its age has earned:

| Hole | Lifetime | `eol` from | `critical` from |
|---|---|---|---|
| any wormhole | 24 h | 20 h | 23 h |
| C6 to known space | 48 h | 44 h | 47 h |
| drifter (C14 to C18) to known space | 16 h | 12 h | 15 h |

Age is `now - created_at` (an import keeps the connection's original `connected_at`
there). Known space is class 7, 8 or 9. A ghost endpoint has no class, so a hole into one
runs on the 24 h clock.

An edge already at `eol` is judged from its mark instead: `critical` once
`time_status_updated_at` is 3 h old. A pilot's EOL mark often comes from a scan of a hole
older than the map knows, so the mark beats the age.

**Invariants**

- Only escalates. `stable`, `eol` and `critical` marks set by a pilot are never lowered,
  and an unknown (`null`) hole stays unknown until it earns `eol`.
- Stops at `critical`. `expired` (in game "Expired, closure imminent") is only ever set
  by a pilot, and an expired hole is left alone.
- The mark lands on the edge; the `map_conn_sync` trigger carries it to the linked
  signatures and stamps `time_status_updated_at`.
- Stargate edges never age.
- One `connections.aged` entry per mark, with no character.
- The lifetime the class pair gives a hole rides along on the connection as
  `lifetime_hours`, so the client can count down: from a mark, 4 h (`eol`) or 1 h
  (`critical`) after `time_status_updated_at`; before one, at most `created_at` plus the
  lifetime, since when a hole was mapped is at best when it opened. Every wormhole gets
  a countdown, marked or not, so the estimate reads 4 h and 1 h left at the ages the
  loop marks it; past the deadline it reads "any moment now".

### Expiry

No wormhole lives 3 days. Every wormhole edge whose `created_at` is older than that is
removed, along with the placements it strands (the same orphan rule as the manual stale
sweep: unpinned, not home, not rally, and now edgeless). One `connections.expired` entry
per map per run.

The signatures it was linked to are unlinked, not deleted; the
[signature expiry](#see-also--other-periodic-work) collects them on its own schedule,
since a wormhole signature that old is past its 3 day cutoff too.

## Structure watch

Reads what members share about their corporations' structures, for the structures card and
the two structure alerts (`src/structure_watch.rs`). Unlike status polling it does not
care whether anyone has the app open.

**Who is read.** Every character of a user who turned on `structures_shared` for at least
one map they still have a grant on (`map_structure_sharers`), is in a player corporation,
and holds a token with one of the two optional scopes. The switch is per user per map and
off by default: a grant on a map is given, not asked for, so without it anyone could add a
corporation to their map and read its structures.

**What is read, once a minute for whoever is due:**

- **Structure list, hourly per character.** `GET /corporations/{id}/structures` replaces
  `corporation_structures` for that corporation and stamps the character in
  `corporation_structure_readers`. A 403 (no Station Manager role) removes the stamp and
  the character is asked again in six hours.
- **Notifications, every ten minutes per character** (ESI's cache). The ones about
  structures become `structure_events`, one row per corporation however many of its
  characters received it, with a `structure_event_receipts` row per recipient. The rest
  are dropped unread. The characters of one corporation are read in turn, spread over the
  ten minutes, so three sharing directors see an attack within about three.

**Who sees it.** A map sees an event through a receipt of a sharing character, and a
corporation's list through a sharing character in that corporation who read it in the last
day. So a member shares only what their own character could read: one without the roles
adds nothing, whatever a director of the same corporation shares elsewhere.

**Invariants & expected behaviour**

- Nothing is read for a user who shares with no map, and turning the switch off hides
  everything that came through them at once. The rows stay until retention removes them.
- Each change publishes `structures_changed` to the maps the character shares with.
- Which events an alert speaks about is its own choice (`map_alerts.structure_events`);
  null is the usual set for its kind, which leaves out the routine ones (anchoring, came
  online, refuelled, services offline).
- An event is offered to those maps' alerts the first time a character receives it, and
  only if it is under two hours old, so the first read of a character does not replay
  weeks of history into Discord. Claims keep a second recipient from repeating it.
- After a list is read, each of those maps' fuel alerts is checked against it. The claim
  is keyed by structure and by when its fuel runs out, so an alert fires once per refuel.
- An event's key is corporation, type, subject and time, not ESI's notification id.
- Skips a tick while Tranquility is down, like the other pollers.

## Discord alerts

Evaluating an alert and sending its message are separate, so a slow or dead Discord
costs messages and never holds up anything else (`src/alerts/mod.rs`).

- Evaluation decides which alerts fire and claims each occasion in
  `map_alert_deliveries` before anything is sent. Map changes are evaluated by a
  subscriber to every map's events (a placement for proximity and jump range, a wormhole
  for proximity); killmails by a worker the ingest hands them to; structure events and
  fuel timers by the [structure watch](#structure-watch) as it reads them.
- The active alerts are cached in memory. Any change logged to `map_alert_events` (which
  every write to an alert or its destination is) invalidates the copy at once, and it is
  reloaded at least every minute regardless.
- Messages go to a delivery queue of 256, sent four at a time. When it is full the new
  message is dropped with a warning and its claim handed back: a backlog that deep means
  Discord is down or throttling, and news that old is not worth sending late.
- The event subscriber can still fall behind the 128-event channel. It logs that and
  replays every placement and wormhole made since the last event it took (with 30 s of
  slack, at most 10 minutes) on maps with a proximity or jump-range alert. The claims
  make the replay harmless for what was already handled.

## Retention sweep

Once a day (`retention::sweep`), rows that only ever accumulate are dropped:

| Table | Removed | Why that long |
|---|---|---|
| `map_alert_deliveries` | `killmail:`, `structure_event:` and `fuel:` keys older than 30 days; `placement:` keys older than 30 days whose placement no longer exists | a delivery is the dedup record, so it stays while its occasion can recur; a killmail is only offered once |
| `structure_events` | older than 30 days | the card shows a week |
| `corporation_structures` | not listed for 7 days | nobody reads for that corporation any more |
| `map_alert_events` | older than 90 days | the alert settings page shows the newest 50 to 200 |
| `sessions` | past `expires_at` | already refused at the door |

Delivery keys of any other shape are kept. A placement removed and then restored by undo
keeps its id, so a delivery swept after the removal can let that alert fire once more; that
takes a removal undone within the 7 day history of a delivery at least 30 days old.

`oauth_login_flows` is cleaned separately (see below).

## See also — other periodic work

Documented with their own tables; listed here so the background-work picture is in one
place:

- Access-token refresh from the stored refresh token
  ([`esi_tokens`](./database/authentication.md#esi_tokens)).
- Cleanup of expired
  [`oauth_login_flows`](./database/authentication.md#oauth_login_flows), done whenever a
  new handshake starts rather than on a timer.
- Signature expiry: unlinked wormhole signatures older than 3 days and other signatures
  untouched for 7 days are deleted (`maps::signatures::expire_signatures`).
- Pruning of connection-jump observations no connection claimed within 10 minutes
  ([`map_connection_jumps`](./database/mapping.md#map_connection_jumps)).
- Naming the characters, corporations and alliances that killmails and sovereignty only
  give ids for. For killmails, every minute, over the kills the live stream stored since
  the last pass (`killmails.ingest_seq` past `zkb_state.named_seq`, within the card's
  7-day window): organisations one at a time through `entities::ensure` (the card wants
  their tickers), pilots a thousand at a time through `/universe/names`. A batch ESI
  fails on is retried for three passes before the mark moves past it. Every kill in EVE
  is named, not only those in mapped systems: a system mapped later should show its week
  of kills with names at once, and alerts, the access search and threat analysis read the
  same names. Ids ESI no longer knows are noted in
  [`unresolvable_entities`](./database/universe.md#unresolvable_entities) and left alone
  for 30 days rather than asked for on every pass; a bulk call one of them fails is
  halved until the dead id is found.
