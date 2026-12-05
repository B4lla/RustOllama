SELECT w.workspace_id,w.retired FROM owner_workspace w JOIN local_owner l USING(owner_id)
WHERE l.singleton=1 AND l.linux_uid=?1 AND w.workspace_id>?2 ORDER BY w.workspace_id LIMIT ?3;
