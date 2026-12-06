SELECT count(*) FROM owner_preference p WHERE NOT EXISTS (
 SELECT 1 FROM owner_preference_scope s JOIN local_owner l USING(owner_id)
 WHERE s.owner_id=p.owner_id AND s.kind=p.scope_kind AND s.id=p.scope_id
);
