# Live wormies vs wormies-beta

Audit of the live Laravel app and Alliance Auth plugin (`Thrainkrilleve/wormies`) against this Rust beta. Status is what a pilot or map manager can do, not an internal module name.

| Status | Meaning |
| --- | --- |
| Present | The beta does this for the same job. |
| Partial | The beta has a related feature that does not yet match live. |
| Missing | Live has it. The beta does not. |
| Beta only | The beta has it. Live does not. |
| Deferred | Listed so it is not forgotten. Not part of this rollout. |

## Required before the live server moves

| Feature | Live | Beta | Status |
| --- | --- | --- | --- |
| Discord `/link` and member map access | A second Discord app. `/link` ties a Discord user to the signed-in account. A manager connects one server and picks Member or Viewer. Linked members of that server get that role. Hand-edited character, corporation, or alliance grants still win. `/unlink` drops only the derived grants. | `/link` in the server named by `DISCORD_ACCESS_GUILD_ID` opens a one-time confirm page. Confirming while signed in grants `DISCORD_ACCESS_ROLE` (`viewer` or `member`) on each of the user's characters, on maps a manager has opted in. Hand grants win. `/unlink` drops only the derived rows. One guild and one role for the instance. Membership is re-checked with the bot token at sign-in and hourly; leaving the server, or losing the optional `DISCORD_ACCESS_ROLE_ID` role, drops only the Discord-derived grants, and a Discord error keeps them. Nicknames are set from the main character (preferred, else first) as on live, unless `DISCORD_NICKNAME_SYNC=false`. The member roster is not in this slice. | Present |
| EVE-Scout Thera and Turnur on the map | Per-map setting, off by default. A scheduled job adds and refreshes signatures and connections, and removes holes that left the public feed. A hole is kept when its far side is within the jump limit of home or a pinned system. A failed fetch changes nothing. | A manager can keep the public holes on the map. Every half hour the server adds a hole whose far side is within the map's stargate-jump limit (default 5, set from 0 to 50) of home or a pinned system, and removes managed holes that no longer qualify. No home and no pin keeps nothing. A failed fetch changes nothing. Hand-drawn connections stay. The plus button still places one hub's current list without that limit. | Present |
| Limited map access badge | The map shows "Limited map access" when the map restricts who can see it and the active character is not on that list, even if another of the user's characters is. | The status bar shows "Limited map access" when the map is private, someone besides the owner is on the access list, and the active character is not covered. A public map and an owner-only map do not warn. A grant on another of the user's characters still warns. | Present |
| Alliance Auth group and state ACLs | The plugin login and map access use groups and states. | OIDC login and `aa_group` / `aa_state` grants are in. | Present |

## Account and sign-in

| Feature | Status | Notes |
| --- | --- | --- |
| EVE SSO login, add character, preferred character | Present | Beside Alliance Auth with `ALLIANCEAUTH_ONLY=false`, as on live; it returns to live's `/eve/callback`. |
| Alliance Auth OIDC login | Present | Live plugin also issues claims and a character-token broker. The beta consumes that broker. |
| ESI token refresh without storing AA refresh tokens | Present | |
| Personal access tokens | Present | |
| Discord account link and unlink for the signed-in user | Present | OAuth identify, and `/link` for membership access. |
| Scopes page | Present | |

## Map

| Feature | Status | Notes |
| --- | --- | --- |
| Create, rename, delete, list maps | Present | |
| Systems, connections, signatures, paste | Present | |
| Ghost / unmapped holes and claimed aliases | Present | Live gained this in the ghost-node work. |
| Chain and per-system alias schemes, bookmark formats | Present | Per-system numbering is beta only. |
| Mass, lifetime, ship size, connection type, preserve mass | Present | |
| Connection jumps and rolling | Partial | Rolling is documented in the beta. Live records jumps. Confirm the same mass steps before rollout. |
| Stale connection cleanup | Present | |
| Pin, ignore list, status, occupier, notes | Present | |
| Home and rally | Present | Beta allows several homes and two rallies. |
| Watch list and personal watch list | Present | Personal watch list is beta only. |
| Layout editor and per-viewer background image | Present | |
| Tabs | Beta only | |
| Undo / redo | Beta only | |
| Map transfer import and export | Present | Confirm the live JSON still imports before cutover. |
| Moving users, Discord links and maps from live | Present | Live `wormies:export-beta` writes one bundle; `wormholesystems import-live` reads it. Imported users have no Alliance Auth subject until their first login, which adopts them, so nobody links Discord again. One Discord server per instance: a map tied to another server keeps its contents, not its Discord access. |
| Public map and share link | Present | |
| Character, corporation, and alliance grants, expiry, ownership transfer | Present | |
| Threat analysis and killmail card | Present | |
| Alerts, webhooks, Discord DM and channel delivery | Present | |
| Structure list and structure fuel alerts | Beta only | |
| Skyhooks and sovereignty | Present | |
| Autopilot, wormhole filters, route preference, waypoints | Present | |
| Character presence and jump tracking | Present | Also maps jumps from the location poll with no tab open, polls pilots who share their movements on a map whether or not a tab is open, and puts the wormhole a pilot logs in to on the map. The Laravel build needed an open tab for all of it. |
| Live server status indicator | Beta only | |

## Deferred

| Feature | Status | Notes |
| --- | --- | --- |
| Poco | Deferred | Work in progress was saved on the COMP branch `comp-local-pre-pr25-20261128`. Do not port it for this rollout. |

## Not a pilot feature

The Alliance Auth plugin (sidebar link, OIDC claims, character-token broker, extra allowed origins) stays with the live repo. The beta is the relying party. Rollout does not replace the plugin. It points the plugin's allowed origins at the beta as well as, or instead of, the Laravel app.
