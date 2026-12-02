# Releasing

Pushing a `vX.Y.Z` tag is the release. Austin pushes tags; an agent does not create or move them. `wsctl-v*` tags are separate and release only the `wsctl` installer.

1. On a branch, set `version` in `Cargo.toml` to `X.Y.Z`, and the same `"version"` near the top of `docs/openapi.json` (CI regenerates that file and fails if it differs), and move the `[Unreleased]` entries in `CHANGELOG.md` under `## [X.Y.Z] - <date>`. Merge it to `main` once CI is green.
2. Tag that merge commit on `main` and push the tag:

   ```bash
   git checkout main && git pull && git tag vX.Y.Z && git push origin vX.Y.Z
   ```

   The Images workflow stops if the tag is not `v` plus the `Cargo.toml` version. Otherwise it publishes `ghcr.io/<owner>/<repo>-api` and `-web` tagged `X.Y.Z` and `X.Y` (no `v`).
3. On the server, set `WS_VERSION=X.Y.Z` in `.env` (with `WS_IMAGES=pull` and `WS_IMAGE_PREFIX=ghcr.io/<owner>/<repo>`), then:

   ```bash
   docker compose pull && docker compose up -d
   ```

   The API runs its database migrations when it starts. The repository is private, so its packages are too: the server needs `docker login ghcr.io` once, with a token that can read packages.

To roll back, set `WS_VERSION` to the previous release and run the same two commands. A release that added migrations also needs the database backup taken before the upgrade.

Do not move or reuse a tag. A fix is a new patch version.
