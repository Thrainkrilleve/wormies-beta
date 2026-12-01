# Server rollout checklist

Do not run this until Discord map access and scheduled EVE-Scout refresh match live, and Austin has signed off. This file does not deploy anything.

Use example hosts only in tickets and configs that get committed. Real hosts, Discord ids, tokens, and corporation or pilot names stay in the secret store.

## Before the window

1. Tag the beta commit Austin will run. Do not move an existing tag.
2. Write down the live Laravel image tag and the database name. That pair is the rollback target.
3. Take a logical backup of the live database and confirm it restores on a scratch server.
4. Take a copy of the live object storage used for map background images.
5. Freeze map-transfer exports from live for every map that must survive. The beta importer is the migration path for map contents. Account rows, Discord links, and derived Discord grants need a separate copy if they are not in that export.
6. Create the beta OIDC client in Alliance Auth, or add the beta callback `https://<beta-host>/auth/allianceauth/callback` to the existing client. Register that exact URI. No wildcards.
7. Set `WORMHOLESYSTEMS_ALLOWED_URLS` on the plugin to the beta origin, and keep `WORMHOLESYSTEMS_URL` on the live origin until the sidebar should move.
8. Prepare the beta environment: database URL, EVE client id and secret, Alliance Auth base URL, client id, and secret, the character-token broker credentials, Discord application values, and the public base URL. No secret goes in git.
9. Run the beta migrations against an empty database and smoke-test login with a throwaway character.

## During the window

1. Put the live app in maintenance so new map writes stop.
2. Take a second backup.
3. Export each live map and import it into the beta, or restore a transformed database if a later migration script replaces the export. Check one chain: systems, connections, signatures, and access.
4. Point DNS or the reverse proxy at the beta. Keep the live app installed and stopped, not deleted.
5. Confirm Alliance Auth login, EVE login, a map load, and a signature paste.
6. Confirm a Discord `/link` from an alt test account grants the role configured for that server, and that `/unlink` removes only that grant.
7. Confirm a map with EVE-Scout sync on shows Thera or Turnur holes and drops a hole that is no longer in the public feed after one refresh.

## Rollback

1. Point DNS or the proxy back at the live Laravel app.
2. Start the live app against the backup taken at the start of the window if the beta accepted writes that must not stand. If the window was read-only after the backup, the pre-window backup is enough.
3. Remove the beta callback from the OIDC client if it should not remain.
4. Leave `WORMHOLESYSTEMS_URL` on the live origin.

Do not drop the live database as part of rollback.
