# Changelog

Changes in this repository (the Alliance Auth build of Wormhole Systems) are listed here. Work merged from upstream is not repeated.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project follows [Semantic Versioning](https://semver.org/spec/v2.0.0.html). A `vX.Y.Z` tag is the release; `docs/RELEASING.md` has the steps.

## [Unreleased]

### Changed

- Merged upstream through `5885418`: tabs on every map (the `TABS_MAP_IDS` setting is gone), corrected wormhole effect strengths, map layout fixes, and the desktop overlay on the landing page.

### Added

- A weekly workflow opens a pull request when upstream has new commits, or an issue when they conflict. `docs/UPSTREAM.md` is the checklist for a sync.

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

[Unreleased]: https://github.com/Thrainkrilleve/wormies-beta/compare/v0.1.0...HEAD
[0.1.0]: https://github.com/Thrainkrilleve/wormies-beta/releases/tag/v0.1.0
