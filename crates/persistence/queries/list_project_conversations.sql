SELECT c.conversation_id,c.created_ms,t.title
FROM local_owner l JOIN conversation c USING(owner_id)
JOIN conversation_project b USING(owner_id,conversation_id)
JOIN owner_project p USING(owner_id,project_id)
JOIN owner_workspace w USING(owner_id,workspace_id)
LEFT JOIN conversation_title t ON t.owner_id=c.owner_id AND t.conversation_id=c.conversation_id
WHERE l.singleton=1 AND l.linux_uid=?1 AND p.project_id=?2
 AND p.retired=0 AND w.retired=0 AND c.deleted_ms IS NULL AND c.conversation_id>?3
ORDER BY c.conversation_id LIMIT ?4;
