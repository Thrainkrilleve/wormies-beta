# Changelog

Changes in this repository (the Alliance Auth build of Wormhole Systems) are listed here. Work merged from upstream is not repeated.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project follows [Semantic Versioning](https://semver.org/spec/v2.0.0.html). A `vX.Y.Z` tag is the release; `docs/RELEASING.md` has the steps.

## [Unreleased]

### Added

- Sign in with [Sovrel](https://github.com/Thrainkrilleve/Sovrel) instead of Alliance Auth. Two optional settings point the Alliance Auth mode at another provider: `AA_DISCOVERY_URL` (its OpenID discovery document) and `AA_TOKEN_BROKER_URL` (where ESI access tokens are borrowed). Both default to Alliance Auth's addresses, so existing installs are unchanged. The authorization request now carries a `nonce`, which Sovrel requires. See `docs/allianceauth.md`.

## [0.1.8] - 2026-12-02

### Added

- Open tabs pick up a new release by themselves. After a deploy, when the sockets reconnect, the page sees the new build (SvelteKit's `version.json`, also polled every five minutes, or the API's new `version` in `GET /api/instance`), shows "A new version is available" and reloads ten seconds later, waiting while a dialog is open, a text field has the focus or a write is in flight. It reloads itself at most once in ten minutes and otherwise asks. A lazily loaded piece of the old build that is gone from the server reloads the page instead of breaking it, and moving to another page loads it fresh. ([#22](https://github.com/Thrainkrilleve/wormies-beta/pull/22))
- The account menu ends with the version the site is running, the same one an open tab compares against after a deploy. ([#22](https://github.com/Thrainkrilleve/wormies-beta/pull/22))

## [0.1.7] - 2026-12-02

### Added

- Discord nicknames from the main character, ported from the Laravel build: the bot sets a linked member's server nickname to `[ALLIANCE] [CORP] Name` from their preferred character (or their first), cut to 32 characters by shortening the name. It does so on linking, at sign-in, when the preferred character changes, and hourly for every linked account; unlinking clears it. On by default; `DISCORD_NICKNAME_SYNC=false` turns it off. The bot needs Manage Nicknames and cannot rename the server owner or anyone ranked above it.
- A pilot who logs in inside a wormhole the map does not have (or is first seen there after a restart) puts that system on the maps they build, unconnected, beside home, so their jumps from there go on the map too. Known space and systems a map ignores are left alone.

### Changed

- Tracking no longer needs a tab open. A pilot whose user shares their movements on a map they can edit is polled whether or not any page is open, so the map keeps building itself. Users who share nowhere are still polled only while they have the app open.

### Fixed

- A test that holds a desktop-app lease no longer races the jump-mapping tests that share its character.

## [0.1.5] - 2026-12-02

### Added

- A warning, once per character, when Alliance Auth lends no ESI token for it (`no_token`), and one when pilots are active but none of their characters has had a usable token for 10 minutes. Both used to drop out of tracking without a word. ([#19](https://github.com/Thrainkrilleve/wormies-beta/pull/19))

- Jumps go on the map from the location poll, whether or not anyone has the map open. A tracked pilot's jump out of a mapped system through a wormhole places the system and connects it (or resolves the lone unflown hole there); stargate jumps change nothing, as before. An open map still asks which signature it was and links the answer to that connection. Until now only an open map tab drew jumps, as on the Laravel build. ([#19](https://github.com/Thrainkrilleve/wormies-beta/pull/19))

### Changed

- With EVE SSO beside Alliance Auth, **Add character** and **Grant missing permissions** go through EVE for every account, Alliance Auth ones included, so a pilot can add a scanner alt that Alliance Auth does not hold. An Alliance Auth sync keeps those characters and their EVE tokens, and **Sync from Alliance Auth** on the characters page still pulls in what Alliance Auth holds. ([#19](https://github.com/Thrainkrilleve/wormies-beta/pull/19))
- `docs/allianceauth.md` and `docs/ROLLOUT.md` cover EVE SSO beside Alliance Auth and the permission every admitted state needs for tracking. ([#19](https://github.com/Thrainkrilleve/wormies-beta/pull/19))

### Fixed

- The bundled Caddyfile, and the proxy rules `wsctl integrate` prints, send `/eve/*` to the API, so EVE SSO beside Alliance Auth can return to the Laravel build's `/eve/callback`. The sign-in button now starts at `/auth/eve/login`, which every setup already routes. ([#19](https://github.com/Thrainkrilleve/wormies-beta/pull/19))

## [0.1.4] - 2026-12-02

### Added

- `ALLIANCEAUTH_ONLY=false` offers "Sign in with EVE Online" beside Alliance Auth, as the Laravel build did, so pilots without an Alliance Auth account (allies, guests from a Discord `/link`) can sign in and be tracked. Their ESI tokens are kept here; Alliance Auth accounts still borrow theirs. `/eve` and `/eve/callback` are the Laravel build's addresses, so its EVE application works unchanged. ([#18](https://github.com/Thrainkrilleve/wormies-beta/pull/18))

### Changed

- After a Discord `/link` is confirmed, the page opens the map that grants access from Discord. With more than one such map it lists them. ([#18](https://github.com/Thrainkrilleve/wormies-beta/pull/18))

## [0.1.3] - 2026-12-02

### Fixed

- The Alliance Auth sidebar link (`/auth/allianceauth?add_to_account=1`, the address the plugin has always opened) signs in instead of showing a 404. ([#16](https://github.com/Thrainkrilleve/wormies-beta/pull/16))

## [0.1.2] - 2026-12-02

### Added

- A weekly workflow opens a pull request when upstream has new commits, or an issue when they conflict. `docs/UPSTREAM.md` is the checklist for a sync. ([#14](https://github.com/Thrainkrilleve/wormies-beta/pull/14))

### Changed

- Merged upstream through `5885418`: tabs on every map (the `TABS_MAP_IDS` setting is gone), corrected wormhole effect strengths, map layout fixes, and the desktop overlay on the landing page. ([#14](https://github.com/Thrainkrilleve/wormies-beta/pull/14))

## [0.1.1] - 2026-12-01

### Changed

- With Alliance Auth sign-in, the site goes straight to Alliance Auth instead of showing the landing page, and signing out lands on a plain sign-in page. ([#12](https://github.com/Thrainkrilleve/wormies-beta/pull/12))

### Fixed

- The zKillboard feed no longer asks for kills that do not exist yet. Once caught up it polls only the feed's head, and fetches the next kill after the head has counted it. zKillboard blocks addresses that send too many 404s. ([#13](https://github.com/Thrainkrilleve/wormies-beta/pull/13))

## [0.1.0] - 2026-12-01

First tagged release of this build.

### Added

- Alliance Auth as the sign-in provider. Map access follows Alliance Auth groups and states, and EVE tokens come from the Alliance Auth character-token broker.
- Discord server membership grants map access. One server per install (`DISCORD_ACCESS_GUILD_ID`), with viewer or member access. ([#7](https://github.com/Thrainkrilleve/wormies-beta/pull/7))
- Discord membership is checked again at sign-in and every hour. Someone who left the server, or lost the required role, loses the access it gave them. ([#8](https://github.com/Thrainkrilleve/wormies-beta/pull/8))
- Thera and Turnur holes refresh from EVE-Scout every 30 minutes, when a manager turns it on for a map. ([#3](https://github.com/Thrainkrilleve/wormies-beta/pull/3))
- Scheduled EVE-Scout holes stay within a stargate jump limit of the map's home or pinned systems, 5 by default. ([#4](https://github.com/Thrainkrilleve/wormies-beta/pull/4))
- `wormholesystems import-live` brings users, characters, Discord links and maps over from the live app's `wormies:export-beta` bundle. An imported user's first Alliance Auth sign-in takes over their imported account. ([#9](https://github.com/Thrainkrilleve/wormies-beta/pull/9))
- The live-versus-beta parity table and the server rollout checklist. ([#2](https://github.com/Thrainkrilleve/wormies-beta/pull/2))

### Changed

- The limited-access badge shows only when the active character is left out of a restricted map. ([#6](https://github.com/Thrainkrilleve/wormies-beta/pull/6))
- Images publish to this repository's own GitHub registry name, amd64 only. `import-live --dry-run` counts characters and Discord grants too. ([#10](https://github.com/Thrainkrilleve/wormies-beta/pull/10))

[Unreleased]: https://github.com/Thrainkrilleve/wormies-beta/compare/v0.1.8...HEAD
[0.1.8]: https://github.com/Thrainkrilleve/wormies-beta/compare/v0.1.7...v0.1.8
[0.1.7]: https://github.com/Thrainkrilleve/wormies-beta/compare/v0.1.5...v0.1.7
[0.1.5]: https://github.com/Thrainkrilleve/wormies-beta/compare/v0.1.4...v0.1.5
[0.1.4]: https://github.com/Thrainkrilleve/wormies-beta/compare/v0.1.3...v0.1.4
[0.1.3]: https://github.com/Thrainkrilleve/wormies-beta/compare/v0.1.2...v0.1.3
[0.1.2]: https://github.com/Thrainkrilleve/wormies-beta/compare/v0.1.1...v0.1.2
[0.1.1]: https://github.com/Thrainkrilleve/wormies-beta/compare/v0.1.0...v0.1.1
[0.1.0]: https://github.com/Thrainkrilleve/wormies-beta/releases/tag/v0.1.0
