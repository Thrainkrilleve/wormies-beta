-- Map access derived from membership of the Discord server named in the environment.
-- The guild id is not stored: one instance, one server. A manager still opts each map in.
-- `grant_source` distinguishes those rows from a grant somebody set by hand, so unlinking
-- can remove only the derived ones.

alter table maps
    add column discord_member_access boolean not null default false;

alter table map_access
    add column grant_source text
        check (grant_source is null or grant_source = 'discord');

create table discord_link_codes (
    code text primary key,
    discord_user_id text not null,
    username text not null,
    guild_id text not null,
    expires_at timestamptz not null,
    used_at timestamptz
);
