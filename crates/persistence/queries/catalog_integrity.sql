SELECT (SELECT count(*) FROM owner_project p LEFT JOIN owner_workspace w USING(owner_id,workspace_id)
 WHERE w.workspace_id IS NULL OR (w.retired=1 AND p.retired=0))
 + (SELECT count(*) FROM conversation_project b LEFT JOIN conversation c USING(owner_id,conversation_id)
 LEFT JOIN owner_project p USING(owner_id,project_id)
 WHERE c.conversation_id IS NULL OR p.project_id IS NULL OR (p.retired=1 AND c.deleted_ms IS NULL));
