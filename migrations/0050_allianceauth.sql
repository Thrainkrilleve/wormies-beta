-- Alliance Auth as an optional sign-in provider.
--
-- EVE SSO stays the default. These tables are only written when AA_BASE_URL,
-- AA_CLIENT_ID and AA_CLIENT_SECRET are set. `aa_user_id` is the stable account
-- key (the OIDC `sub`). Map grants keep matching characters, corporations and
-- alliances; `aa_group` and `aa_state` name Alliance Auth groups and states.
-- Their `subject_id` is a stable negative hash of the name, so it cannot collide
-- with an EVE id and the existing unique (map_id, subject_id) still holds.
--
-- `aa_credentials` stores the OIDC refresh token only. Alliance Auth access
-- tokens expire in about a minute, so they are never kept. ESI refresh tokens
-- that sometimes arrive inside the characters claim are discarded, not stored.

alter table users add column aa_user_id text;
create unique index users_aa_user_id on users (aa_user_id) where aa_user_id is not null;

-- A row with a null refresh token is a scope list only: Alliance Auth holds the
-- ESI refresh token and lends a short-lived access token when tracking needs one.
alter table esi_tokens alter column refresh_token drop not null;

alter type subject_type add value 'aa_group';
alter type subject_type add value 'aa_state';

alter table map_access add column subject_name text;

-- The handshake kind check learned a third value. In-flight rows are ten minutes
-- old at most; the constraint change does not touch them.
alter table oauth_login_flows drop constraint oauth_login_flows_kind_check;
alter table oauth_login_flows add constraint oauth_login_flows_kind_check
    check (kind in ('eve_login', 'discord_link', 'allianceauth'));

create table aa_credentials (
    user_id       bigint primary key references users (id) on delete cascade,
    refresh_token text not null,
    updated_at    timestamptz not null default now()
);

create table user_aa_membership (
    user_id          bigint primary key references users (id) on delete cascade,
    state_name       text,
    state_subject_id bigint,
    refreshed_at     timestamptz not null default now()
);

create table user_aa_groups (
    user_id    bigint not null references users (id) on delete cascade,
    name       text not null,
    subject_id bigint not null,
    primary key (user_id, name)
);

create index user_aa_groups_subject on user_aa_groups (subject_id);
create index user_aa_membership_state on user_aa_membership (state_subject_id);

-- Group and state ids join the same way a corporation id does, so `map_user_roles`
-- keeps taking the highest live grant without knowing which provider signed in.
create or replace view user_subjects as
    select user_id, id as subject_id from characters where user_id is not null
    union all
    select user_id, corporation_id from characters where user_id is not null
    union all
    select user_id, alliance_id from characters
    where user_id is not null and alliance_id is not null
    union all
    select user_id, subject_id from user_aa_groups
    union all
    select user_id, state_subject_id as subject_id from user_aa_membership
    where state_subject_id is not null;

-- `subject_name` is new and goes at the end: replacing a view can only append columns.
create or replace view map_access_live as
    select a.id, m.id as map_id, a.subject_type, a.subject_id, a.role, a.expires_at,
           a.created_at, a.subject_name
    from map_access a
    join maps m on coalesce(m.parent_id, m.id) = a.map_id
    where a.expires_at is null or a.expires_at > now();
