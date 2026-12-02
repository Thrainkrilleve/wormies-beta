# Server rollout checklist

Do not run this until Discord map access and scheduled EVE-Scout refresh match live, and Austin has signed off. This file does not deploy anything.

Use example hosts only in tickets and configs that get committed. Real hosts, Discord ids, tokens, and corporation or pilot names stay in the secret store.

## Before the window

1. Tag the beta commit Austin will run. Do not move an existing tag. The Images workflow publishes `ghcr.io/<owner>/<repo>-api` and `-web` under this repository's own name, tagged with the release version, and `main` and `sha-<commit>` from every push to main. A private repository publishes private packages: on the server, run `docker login ghcr.io` once with a token that can read packages, then set `WS_IMAGES=pull`, `WS_IMAGE_PREFIX=ghcr.io/<owner>/<repo>` and `WS_VERSION` to that tag in `.env`. Building on the server from the tagged checkout also works.
2. Write down the live Laravel image tag and the database name. That pair is the rollback target.
3. Take a logical backup of the live database and confirm it restores on a scratch server.
4. Take a copy of the live object storage used for map background images.
5. Install the live app version with `wormies:export-beta`, and dry-run the import on a test stack: `php artisan wormies:export-beta /tmp/bundle.json` on live, then `docker compose exec -T api wormholesystems import-live --dry-run - < bundle.json` on the test beta. The bundle carries users, their characters, Discord links, every map (as the same file the map export writes) with its owner, and each map's Discord server and derived grants. It names real accounts: keep it out of git and delete it after the window.
6. Create the beta OIDC client in Alliance Auth, or add the beta callback `https://<beta-host>/auth/allianceauth/callback` to the existing client. Register that exact URI. No wildcards.
7. Set `WORMHOLESYSTEMS_ALLOWED_URLS` on the plugin to the beta origin, and keep `WORMHOLESYSTEMS_URL` on the live origin until the sidebar should move.
8. Prepare the beta environment: database URL, EVE client id and secret, Alliance Auth base URL, client id, and secret, the character-token broker credentials, Discord application values, and the public base URL. No secret goes in git. If live offered EVE SSO beside Alliance Auth (`ALLIANCEAUTH_ONLY=false`), set the same in the beta with live's EVE application and `EVE_REDIRECT_URI=https://<beta-host>/eve/callback`.
9. Run the beta migrations against an empty database and smoke-test login with a throwaway character.
10. In Alliance Auth, give every state and group the beta's OIDC application admits `wormholesystems.access_wormholesystems` as well (see `docs/allianceauth.md`), or those pilots sign in but are never tracked.

## During the window

1. Put the live app in maintenance so new map writes stop.
2. Take a second backup.
3. Run `php artisan wormies:export-beta /tmp/bundle.json` on live, copy the bundle to the beta host, and run `docker compose exec -T api wormholesystems import-live - < bundle.json`. Read its report: users created or merged, Discord links, maps, Discord member access, and every warning. A map whose Discord server is not `DISCORD_ACCESS_GUILD_ID` keeps its contents but not its Discord access. Running it again skips what is already imported. Check one chain: systems, connections, signatures, and access.
4. Move live's Discord application to the beta: copy its `DISCORD_*` values into the beta environment, add `https://<beta-host>/discord/callback` as an OAuth2 redirect, set the Interactions Endpoint URL to `https://<beta-host>/discord/interactions`, and run `wormholesystems discord-register`. That replaces live's slash commands with the beta's. Linked users do not run `/link` again: their links came over in the bundle, and their first Alliance Auth login takes over the imported account.
5. Point DNS or the reverse proxy at the beta. Keep the live app installed and stopped, not deleted.
6. Confirm Alliance Auth login, EVE login (from the sign-in page's second button when EVE SSO is beside Alliance Auth), a map load, and a signature paste. Confirm a pilot from each admitted state shows up as tracked. Confirm a user who was linked on live still shows their Discord account without linking again.
7. Confirm a Discord `/link` from an alt test account grants the role configured for that server, and that `/unlink` removes only that grant.
8. Confirm a map with EVE-Scout sync on shows Thera or Turnur holes and drops a hole that is no longer in the public feed after one refresh.

## Rollback

1. Point DNS or the proxy back at the live Laravel app.
2. Start the live app against the backup taken at the start of the window if the beta accepted writes that must not stand. If the window was read-only after the backup, the pre-window backup is enough.
3. Remove the beta callback from the OIDC client if it should not remain.
4. Point live's Discord application back at live (Interactions Endpoint URL) and run `php artisan discord:register-commands --global` there to put live's slash commands back.
5. Leave `WORMHOLESYSTEMS_URL` on the live origin.

Do not drop the live database as part of rollback.
