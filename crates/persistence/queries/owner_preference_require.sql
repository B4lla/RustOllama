SELECT count(*) FROM owner_preference_scope s JOIN local_owner l USING(owner_id)
WHERE l.linux_uid=?1 AND s.kind=?2 AND s.id=?3 AND s.live=1;
