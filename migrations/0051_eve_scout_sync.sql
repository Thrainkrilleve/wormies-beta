-- Scheduled EVE Scout import. Off until a manager turns it on. Connections this
-- job created are marked so a later pass can drop holes that left the public feed
-- without touching a connection a pilot drew by hand.

alter table maps add column eve_scout_sync boolean not null default false;

alter table map_connections
    add column eve_scout_managed boolean not null default false;
