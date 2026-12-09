# Alliance Auth

Sign-in can come from [Alliance Auth](https://gitlab.com/allianceauth/allianceauth) instead of EVE SSO. EVE SSO stays the default. Alliance Auth is used only when `AA_BASE_URL`, `AA_CLIENT_ID` and `AA_CLIENT_SECRET` are all set. A partial set refuses to start, so a typo cannot quietly leave the install on EVE SSO.

Alliance Auth here means its OIDC provider (`allianceauth-oidc-provider`, django-oauth-toolkit) at `{AA_BASE_URL}/o/`, plus the `allianceauth-wormholesystems` plugin that lends ESI access tokens.

## Wormhole Systems

```sh
AA_BASE_URL=https://auth.example.com
AA_CLIENT_ID=client-id
AA_CLIENT_SECRET=client-secret
WS_PUBLIC_URL=https://map.example.com
```

`WS_PUBLIC_URL` is required in this mode. The callback registered on the OIDC client must be exactly:

```text
https://map.example.com/auth/allianceauth/callback
```

That is `{WS_PUBLIC_URL}/auth/allianceauth/callback`, with no trailing slash on the public URL. For a local stack the same shape is `http://localhost/auth/allianceauth/callback`.

`/auth/login` starts this flow when Alliance Auth is the provider, so the existing buttons keep working. `/auth/allianceauth/login` is the same entry.

Optional:

| Variable | Default | Purpose |
|---|---|---|
| `AA_SCOPES` | `openid profile email` | Scopes on the authorization request. |
| `AA_PERMISSION` | `wormholesystems.access_wormholesystems` | Permission that admits a login. |
| `AA_PERMISSION_CLAIM` | `permissions` | Claim that carries it (a list, a string, or a boolean). |
| `AA_GROUPS_CLAIM` | `groups` | Claim listing group names. |
| `AA_STATE_CLAIM` | `state` | Claim naming the member's state. |
| `AA_CHARACTERS_CLAIM` | `characters` | Claim listing characters. |
| `AA_ALLOWED_GROUPS` | empty | Group names that may also sign in. Comma-separated. |
| `AA_ALLOWED_STATES` | empty | State names that may also sign in. Comma-separated. |
| `AA_MAP_CREATOR_GROUP` | empty | A group that may create maps. |
| `AA_MEMBERSHIP_REFRESH_SECS` | `3600` | How often groups and state are read again. At least 60. |
| `AA_DISCOVERY_URL` | `{AA_BASE_URL}/o/.well-known/openid-configuration` | The provider's OpenID discovery document. Set it for a provider other than Alliance Auth. |
| `AA_TOKEN_BROKER_URL` | `{AA_BASE_URL}/wormholesystems/api/character-token/` | Where ESI access tokens are borrowed. |

EVE's own `EVE_CLIENT_ID`, `EVE_CLIENT_SECRET` and `EVE_REDIRECT_URI` are not required in this mode. `ALLOWED_AFFILIATION_IDS` is not consulted. `MAP_CREATOR_AFFILIATION_IDS` still works, and `AA_MAP_CREATOR_GROUP` is another way to qualify: either match is enough. With neither set, anyone who can sign in may create a map.

A login is refused unless the permission claim grants `AA_PERMISSION`, or the account's group or state is on the allow lists. An empty allow list does **not** mean everyone. Until the plugin emits the permission claim, set `AA_ALLOWED_GROUPS` or `AA_ALLOWED_STATES`.

The stable account key is the OIDC `sub` (`users.aa_user_id`), not a character id. Characters come from `character_id`, `character_name` and the `characters` list. Corporation and alliance ids are taken from the claims when present (`corporation_id`, `alliance_id`, or the main character's `eve_corporation_id` / `eve_alliance_id`) and otherwise from ESI's public affiliation route.

Alliance Auth access tokens expire in about a minute. The session is the application's own cookie, kept alive with the OIDC refresh token, which is rotated when the provider sends a new one. The access token is not stored. ESI refresh tokens that appear inside claims are discarded and never written.

## Alliance Auth

On the Alliance Auth site (`https://auth.example.com` in this example):

1. Install `allianceauth-oidc-provider` and `allianceauth-wormholesystems`.
2. In the OIDC admin, add a confidential application:
   - authorization grant type: authorization code
   - algorithm: RS256
   - redirect URI: `https://map.example.com/auth/allianceauth/callback`
   - skip authorization can be on, so pilots are not prompted on every visit
3. Put that client's id and secret in `AA_CLIENT_ID` and `AA_CLIENT_SECRET`. The same pair is what Wormhole Systems sends as HTTP Basic to `POST {AA_BASE_URL}/wormholesystems/api/character-token/`.
4. Grant `wormholesystems | General | Can access Wormhole Systems` (`wormholesystems.access_wormholesystems`) to the groups or states that should see the mapper. That permission gates the Alliance Auth menu. Wormhole Systems itself reads it from the OIDC claim named by `AA_PERMISSION_CLAIM`, or from `AA_ALLOWED_GROUPS` / `AA_ALLOWED_STATES`.

The token broker returns a short-lived ESI access token only. Wormhole Systems does not persist Alliance Auth's ESI refresh tokens.

Two checks people trip over:

- **Every state or group in `AA_ALLOWED_STATES` / `AA_ALLOWED_GROUPS` also needs `access_wormholesystems`.** The OIDC application decides who may sign in, but the token broker only lends a token to an account holding that permission. A state that can sign in without it signs in fine and is never tracked: the broker answers `no_token`, logged once per character as "Alliance Auth lends no ESI token for this character".
- **The OIDC application's own states and groups come first.** A pilot outside them gets Alliance Auth's "External OAuth Denied" page and never reaches Wormhole Systems. Non-superusers also need `allianceauth_oidc.access_oidc`.

## Sovrel

[Sovrel](https://github.com/Thrainkrilleve/Sovrel) is an OIDC provider with the same token loan, so it can stand in for Alliance Auth without a plugin. With Sovrel at `https://auth.example.com`:

```sh
AA_BASE_URL=https://auth.example.com
AA_DISCOVERY_URL=https://auth.example.com/.well-known/openid-configuration
AA_TOKEN_BROKER_URL=https://auth.example.com/ext/v1/esi-token
AA_CLIENT_ID=svc_...
AA_CLIENT_SECRET=...
AA_SCOPES=openid profile groups characters offline_access
AA_PERMISSION_CLAIM=app_access
WS_PUBLIC_URL=https://map.example.com
```

In Sovrel, **Admin → OIDC Clients**, add a confidential client:

- redirect URI `https://map.example.com/auth/allianceauth/callback`;
- scopes Sign in, Character, Groups and State, Linked characters, and Stay signed in; refresh tokens on;
- the States or groups that may use the mapper;
- the **Location** ESI token loan category.

Sovrel's `app_access` claim is `true` whenever its rules let the pilot in, so it is the permission claim; `AA_ALLOWED_GROUPS` and `AA_ALLOWED_STATES` are not needed. Groups and the state come as slugs (`mapper-users`), not display names. Pilots agree to the loan on Sovrel's consent screen the first time, and only characters that share Location there are tracked. Sovrel answers `no_token` for any character it won't lend, which is logged here once per character as for Alliance Auth.

## Pilots outside Alliance Auth

`ALLIANCEAUTH_ONLY=false` offers **Sign in with EVE Online** beside Alliance Auth, as the Laravel build did. Allies, guests from a Discord `/link`, and anyone without an Alliance Auth account sign in with EVE SSO, and their ESI tokens are kept by Wormhole Systems. It needs an EVE application (`EVE_CLIENT_ID`, `EVE_CLIENT_SECRET`) whose callback is `EVE_REDIRECT_URI`: `https://map.example.com/eve/callback` is the Laravel build's address, so its application works unchanged. Who sees what is still each map's access list; anyone with an EVE character can sign in, as on the Laravel build unless `ALLOWED_AFFILIATION_IDS` is set.

With EVE SSO on, **Add character** and **Grant missing permissions** use EVE for every account, including one that signed in through Alliance Auth: a pilot can add a scanner alt without registering it in Alliance Auth first. Those characters keep their own EVE token, which comes before anything Alliance Auth lends, and an Alliance Auth sync leaves them on the account. **Sync from Alliance Auth** on the characters page (`/auth/allianceauth?link=true`) pulls in the characters Alliance Auth holds.

## Claims the plugin should emit

Wormhole Systems reads these from userinfo (scope-bound claims live there, not in the id token, unless the client asks for them):

| Claim | Used for |
|---|---|
| `sub` | Stable account id. |
| `character_id`, `character_name` | Main character. `eve_character_id` is accepted as a fallback. |
| `characters` | List of `{character_id, character_name, character_owner_hash?, corporation_id?, corporation_name?, corporation_ticker?, alliance_id?, alliance_name?, alliance_ticker?, scopes?}`. |
| `permissions` | List containing `wormholesystems.access_wormholesystems`, or a boolean when `AA_PERMISSION_CLAIM` points at one. |
| `groups` | Group names only. |
| `state` | The member's state name, separate from `groups`. |
| `eve_corporation_id`, `eve_alliance_id` and the matching names and tickers | Main character, when the character list does not carry them. |

`access_token` and `refresh_token` inside `characters` are ignored.

### Not emitted by `allianceauth-wormholesystems` today

The plugin's OIDC validator currently adds `character_id`, `character_name`, `characters` and `discord`. Each character object includes `access_token` and `refresh_token`, which this service drops. It does not emit:

- a `permissions` claim (or a boolean) for `wormholesystems.access_wormholesystems`
- `state` as its own claim
- `groups` as group names only — `allianceauth-oidc-provider` appends the state name onto `groups`, so a state grant cannot be told from a group grant
- `corporation_id` / `alliance_id` (and names and tickers) on each character in `characters`, including alts; only the main character's `eve_*` claims come from the OIDC provider

Until those exist, set `AA_ALLOWED_GROUPS` or `AA_ALLOWED_STATES` for the login gate, expect a state name inside `groups` to match an `aa_group` grant, and rely on ESI for corporation and alliance ids. Map group and state pickers list names seen on a login, so they stay empty until userinfo actually contains them.

## Map access

Grants are still per character, corporation and alliance. Two more subject types, `aa_group` and `aa_state`, name an Alliance Auth group or state. The effective role is the highest match across all of them. Membership is stored at login and refreshed on `AA_MEMBERSHIP_REFRESH_SECS` (hourly by default), the same idea as the affiliation refresh. A failed refresh leaves the last membership in place. A refresh that shows the account no longer passes the gate ends its sessions.

The settings pages name the active provider. The map access page offers group and state pickers when Alliance Auth is the provider. The list is groups and states already seen; a name nobody has signed in with yet is not offered.
