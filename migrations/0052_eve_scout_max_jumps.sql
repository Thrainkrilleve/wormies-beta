-- How far a public hole may sit from home or a pinned system, in stargate jumps.
-- Zero keeps only a hole whose far side is itself home or pinned. No home and no
-- pin keeps nothing.

alter table maps
    add column eve_scout_max_jumps integer not null default 5
        check (eve_scout_max_jumps between 0 and 50);
