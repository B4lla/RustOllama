INSERT INTO owner_project(owner_id,project_id,workspace_id)
SELECT w.owner_id,?2,w.workspace_id FROM owner_workspace w JOIN local_owner l USING(owner_id)
WHERE l.singleton=1 AND l.linux_uid=?1 AND w.workspace_id=?3 AND w.retired=0
AND NOT EXISTS(SELECT 1 FROM owner_project p WHERE p.owner_id=w.owner_id AND p.project_id=?2)
ON CONFLICT(owner_id,project_id) DO NOTHING;
