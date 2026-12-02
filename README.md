<div align="center">

<picture>
  <source media="(prefers-color-scheme: dark)" srcset=".github/assets/logo-dark.svg">
  <img src=".github/assets/logo-light.svg" alt="WormholeSystems" width="88">
</picture>

# WormholeSystems

**A real-time wormhole mapper for EVE Online.**

Shared chain maps, signatures, mass and lifetime per hole, routes through the chain and
live pilot locations, for corporations and alliances living in J-space.

[![CI](https://github.com/wormholesystems/wormholesystems/actions/workflows/ci.yml/badge.svg)](https://github.com/wormholesystems/wormholesystems/actions/workflows/ci.yml)
[![Images](https://github.com/wormholesystems/wormholesystems/actions/workflows/images.yml/badge.svg)](https://github.com/wormholesystems/wormholesystems/pkgs/container/wormholesystems-api)
[![wsctl](https://img.shields.io/github/v/release/wormholesystems/wormholesystems?filter=wsctl-*&label=wsctl)](https://github.com/wormholesystems/wormholesystems/releases/latest)
[![License](https://img.shields.io/github/license/wormholesystems/wormholesystems)](LICENSE)
[![Discord](https://img.shields.io/badge/discord-join-5865F2?logo=discord&logoColor=white)](https://discord.gg/rpfWCzVJS7)

[Open the app](https://wormhole.systems) ·
[Documentation](https://wormhole.systems/documentation) ·
[Self-hosting](#run-your-own) ·
[API](https://wormhole.systems/api/docs)

<br>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset=".github/assets/app-dark.webp">
  <img src=".github/assets/app-light.webp" alt="A wormhole chain on the map, with the signatures, connection and route panels beside it" width="100%">
</picture>

</div>

## What it does

When a corpmate pastes their probe scanner, resolves a hole or marks a connection
end-of-life, it is on your screen before they have finished typing.

- **Map the chain**: add systems and connections by hand, or let jump tracking log them as
  you fly.
- **Track signatures**: paste the probe scanner and the map syncs, then link each wormhole
  to the connection it turned out to be.
- **Watch each hole**: mass and lifetime per connection, so a fleet knows what a hole will
  still take.
- **Plan routes**: the shortest or safest way through the chain, with in-game waypoints
  set for you.
- **See your group**: where every tracked character is, live from ESI.
- **Control access**: per character, corporation or alliance, down to who may edit.
  An Alliance Auth install can also grant by group or state; see [docs/allianceauth.md](docs/allianceauth.md).
- **Get told**: Discord alerts for kills, proximity, and capitals in jump range.
- **Script it**: everything the map screen does is in the [API](./docs/api.md), with
  personal access tokens.

## Desktop app

A companion app for Windows, Linux and macOS keeps mapping out of the browser. It reads
where you are from the game's chat logs and shows that system's signatures in an overlay
above the client.

<img src=".github/assets/desktop-overlay.webp" alt="The overlay over the game: a system's signatures after a paste, two new and one gone, and a note that the jump was mapped and its bookmark copied" width="100%">

- Copy the probe scanner and press a key: the scan is on the map, and what it no longer
  sees is one more key from deleted.
- Jump out of the chain and pick the hole by number: the system is placed, connected and
  linked to its signature, and the bookmark for the way back is on your clipboard.
- Keys mark the hole you just flew as reduced, critical or end of life, and name the
  system you are in.

Download it from the [releases](https://github.com/wormholesystems/wormholesystems/releases?q=Desktop)
(a setup exe or portable zip for Windows, a DMG for macOS, an AppImage for Linux). It
updates itself from there. How it works and how to build it is in
[`desktop/README.md`](./desktop/README.md).

## Run your own

You need Docker, a domain pointed at the machine, and an EVE application from the
[developer portal](https://developers.eveonline.com/) with the `esi-location.*` scopes.

```sh
curl --proto '=https' --tlsv1.2 -sSf https://install.wormhole.systems | sh
wsctl setup
```

`wsctl setup` checks the machine, asks for what it needs, writes `.env` and brings the
stack up. It runs everything itself (Postgres and Caddy included), or uses a Postgres and
a reverse proxy you already have; `wsctl integrate` then prints what that proxy needs.

Sign-in is EVE SSO unless `AA_BASE_URL`, `AA_CLIENT_ID` and `AA_CLIENT_SECRET` are set,
in which case pilots sign in through Alliance Auth. The callback, the permission gate
and the ESI token broker are in [docs/allianceauth.md](docs/allianceauth.md). `wsctl setup`
still asks for an EVE application; those values can stay blank when Alliance Auth is the
provider.

| Command                          | What it does                                               |
| -------------------------------- | ---------------------------------------------------------- |
| `wsctl update`                   | new code and newer static data, dumping the database first |
| `wsctl backup` / `wsctl restore` | the same dump, by hand                                     |
| `wsctl status`                   | what is running and whether it answers                     |

[docs/deployment.md](./docs/deployment.md) covers the rest.

## Developing

Rust ([axum](https://github.com/tokio-rs/axum), [sqlx](https://github.com/launchbadge/sqlx),
Postgres) for the API, [SvelteKit](https://svelte.dev) for the frontend. The whole stack,
the way it runs in production:

```sh
cp .env.example .env       # then fill in the EVE application and contact details
docker compose up -d --build
```

That serves http://localhost. For quick iteration, run Postgres in Docker and the API and
frontend on the host instead:

```sh
docker compose up -d db
cargo install sqlx-cli --no-default-features --features postgres,rustls,sqlx-toml
cargo sqlx migrate run
cargo run -- seed          # the SDE: a few hundred MB the first time
cargo run                  # API on :3000
cd frontend && npm install && npm run dev
```

`cargo test` builds its own database per test and needs `DATABASE_URL` set. The integration
tests are one binary, so one file runs as `cargo test --test it maps_ghost::`. After changing
a query, `cargo sqlx prepare --workspace -- --all-targets` refreshes the offline cache that
CI compiles against; a pre-push hook checks it is current.

<details>
<summary>Where things live</summary>

- `src/`: the API. `src/maps/` holds the rules, `src/api/` only decodes and dispatches.
- `frontend/`: SvelteKit, the map canvas, the panels and their state.
- `frontend/src/docs/`: the user documentation served at `/documentation`.
- `migrations/`: the schema, each file creating its tables in their final shape.
- `wsctl/`: the operator CLI that installs, updates and inspects a deployment.
- `docs/`: how it works underneath: data model, ESI endpoints, background processes.

</details>

## Contributing

Issues and pull requests are welcome. The documentation is the easiest place to start: it
is Markdown in `frontend/src/docs/`, and a new page needs nothing but a file. See
[frontend/src/docs/README.md](./frontend/src/docs/README.md). Security issues go through
[SECURITY.md](./.github/SECURITY.md).

The original Laravel app is archived at
[wormholesystems-legacy](https://github.com/wormholesystems/wormholesystems-legacy). Its
hosted site shut down in November 2026.

## License

MIT. See [LICENSE](./LICENSE). EVE Online and all related materials are the property of
CCP hf.
