INSERT INTO owner_project_name(owner_id,project_id,display_name)
SELECT p.owner_id,p.project_id,?3
FROM owner_project p JOIN local_owner l USING(owner_id)
JOIN owner_workspace w USING(owner_id,workspace_id)
WHERE l.singleton=1 AND l.linux_uid=?1 AND p.project_id=?2 AND p.retired=0 AND w.retired=0
ON CONFLICT(owner_id,project_id) DO UPDATE SET display_name=excluded.display_name;
