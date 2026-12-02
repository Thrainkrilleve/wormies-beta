# Keeping up with upstream

This repository is the Alliance Auth build of [Wormhole Systems](https://github.com/WormholeSystems/wormholesystems). Upstream's work is merged in, not rebased onto: our changes stay as our own commits, and every sync is one merge commit.

## How a sync starts

The **Upstream sync** workflow (`.github/workflows/upstream-sync.yml`) runs every Monday and can be started by hand from the Actions tab. When upstream's `main` has new commits it either:

- opens a pull request from `sync/upstream-<date>` when the merge is clean, or
- opens an issue naming the conflicting files when it is not. Then do the merge by hand (below).

It never pushes to `main` and never merges. While a sync pull request is open it does not open another.

CI does not start on its own on the pull request the workflow opens (GitHub does not let one workflow's pushes start another). **Close and reopen the pull request to run CI.**

### By hand

```bash
git remote add upstream https://github.com/WormholeSystems/wormholesystems.git   # once
git fetch upstream
git checkout -b sync/upstream-$(date +%F) origin/main
git merge upstream/main
# resolve, then: git commit -s
git push -u origin HEAD
```

## Before merging the sync pull request

1. **CI is green.**
2. **Our changes are still there.** Where a file conflicted, or upstream rewrote it, check that these still work:
   - Alliance Auth sign-in, and access from its groups and states (`src/auth.rs`, `src/allianceauth/`, `src/app.rs`)
   - with Alliance Auth, `/` and `/login` go straight to Alliance Auth (`frontend/src/routes/+page.server.ts`, `frontend/src/routes/login/`)
   - Discord membership access (`DISCORD_ACCESS_*`)
   - the zKillboard feed polls only the head once caught up (`src/killmails/stream.rs`)
   - `import-live`, the EVE-Scout refresh and the jump limit, the limited-access badge
   - images publish from this repository (`.github/workflows/images.yml`)
   `src/app.rs`, `tests/common/app.rs` and `README.md` are where conflicts usually land.
3. **Settings.** Compare `.env.example` with the previous release. A new setting may belong in the server's `.env`; a removed one can come out of it.
4. **Migrations.** New files under `migrations/` run by themselves when the API starts, but they mean a database backup before the deploy is required, not optional.
5. **Did upstream remove something we were using?** If a removed setting or type still shows up in our code, take it out of our side too.

## Release it

Same as any release (`docs/RELEASING.md`):

1. On a branch, bump `version` in `Cargo.toml` (patch for fixes, minor when upstream brought features or migrations), set the same `"version"` in `docs/openapi.json`, and add a `CHANGELOG.md` entry. For the upstream part, one line, "Merged upstream through `<commit>`", is enough; upstream's changes are not listed one by one.
2. Merge, then tag `vX.Y.Z` on `main` and push the tag. The tag must equal the `Cargo.toml` version, or the image build stops.

## Deploy on the server

```bash
cd /opt/docker/wormies-beta
docker compose exec -T db pg_dump -U wormholesystems -Fc wormholesystems > backup-$(date +%F).dump
# set WS_VERSION=X.Y.Z in .env
docker compose pull
docker compose down
docker compose up -d
docker compose logs -f api   # until it is up without errors
```

Always `down` then `up -d`; `restart`, or `up -d` alone, does not fully restart it on this server.

Then sign in through Alliance Auth and open a map.

## If it goes wrong

Set `WS_VERSION` back to the previous release, then `docker compose down` and `docker compose up -d`. If the release ran migrations, restore the backup first, while the stack is still up:

```bash
docker compose exec -T db pg_restore -U wormholesystems -d wormholesystems --clean --if-exists < backup-<date>.dump
```
