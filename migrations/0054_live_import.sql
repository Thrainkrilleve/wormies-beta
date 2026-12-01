-- What `wormholesystems import-live` brought over from the Laravel app, so a second run
-- skips what the first one did instead of making a copy. Keyed by the live ids.
create table live_import_users (
    live_user_id bigint primary key,
    user_id      bigint not null references users (id) on delete cascade,
    imported_at  timestamptz not null default now()
);

create table live_import_maps (
    live_map_id bigint primary key,
    map_id      bigint not null references maps (id) on delete cascade,
    imported_at timestamptz not null default now()
);
