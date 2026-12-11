SELECT l.owner_id,w.workspace_id,p.project_id
FROM local_owner l
JOIN conversation c USING(owner_id)
JOIN conversation_project b USING(owner_id,conversation_id)
JOIN owner_project p USING(owner_id,project_id)
JOIN owner_workspace w USING(owner_id,workspace_id)
WHERE l.singleton=1 AND l.linux_uid=?1 AND c.conversation_id=?2
 AND c.deleted_ms IS NULL AND p.retired=0 AND w.retired=0;
