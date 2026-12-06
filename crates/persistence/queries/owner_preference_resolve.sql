SELECT p.value,p.scope_kind,p.scope_id
FROM owner_preference_scope s JOIN local_owner l USING(owner_id)
LEFT JOIN owner_preference p ON p.owner_id=s.owner_id AND p.key=?4 AND (
 (p.scope_kind=0 AND p.scope_id='global') OR
 (p.scope_kind=1 AND p.scope_id=s.workspace_id) OR
 (p.scope_kind=2 AND p.scope_id=s.project_id) OR
 (p.scope_kind=3 AND s.kind=3 AND p.scope_id=s.id))
WHERE l.linux_uid=?1 AND s.kind=?2 AND s.id=?3 AND s.live=1
ORDER BY p.scope_kind DESC LIMIT 1;
