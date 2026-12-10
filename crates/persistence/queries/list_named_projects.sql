SELECT p.project_id,p.workspace_id,p.retired,COALESCE(n.display_name,p.project_id)
FROM owner_project p JOIN local_owner l USING(owner_id)
LEFT JOIN owner_project_name n USING(owner_id,project_id)
WHERE l.singleton=1 AND l.linux_uid=?1 AND p.workspace_id=?2 AND p.project_id>?3
ORDER BY p.project_id LIMIT ?4;
