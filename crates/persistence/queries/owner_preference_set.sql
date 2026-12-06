INSERT INTO owner_preference(owner_id,scope_kind,scope_id,key,value)
SELECT s.owner_id,s.kind,s.id,?4,?5 FROM owner_preference_scope s JOIN local_owner l USING(owner_id)
WHERE l.linux_uid=?1 AND s.kind=?2 AND s.id=?3 AND s.live=1
ON CONFLICT(owner_id,scope_kind,scope_id,key) DO UPDATE SET value=excluded.value;
