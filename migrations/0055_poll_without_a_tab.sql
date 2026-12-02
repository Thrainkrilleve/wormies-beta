-- The characters the tracking poller asks EVE about. Before this, only a user with the app
-- open (a heartbeat within 5 minutes) was polled, so closing every tab stopped tracking.
-- Now a user who shares their movements on some map they can edit is polled whether or
-- not a page is open, and the map builds itself from the poll. Either way the character
-- needs a token EVE has not refused.
create view polled_characters as
select c.id as character_id, c.user_id
from characters c
join users u on u.id = c.user_id
where exists (select 1 from esi_tokens t
              where t.character_id = c.id and t.rejected_at is null)
  and (u.last_active_at > now() - interval '5 minutes'
       or exists (select 1 from map_user_settings mus
                  join map_user_roles r on r.map_id = mus.map_id and r.user_id = mus.user_id
                  where mus.user_id = c.user_id and mus.tracking_allowed
                    and r.role <> 'viewer'));
