INSERT INTO conversation_project(owner_id,conversation_id,project_id)
SELECT c.owner_id,c.conversation_id,p.project_id FROM conversation c JOIN local_owner l USING(owner_id)
JOIN owner_project p ON p.owner_id=c.owner_id JOIN owner_workspace w ON w.owner_id=p.owner_id AND w.workspace_id=p.workspace_id
WHERE l.singleton=1 AND l.linux_uid=?1 AND c.conversation_id=?2 AND p.project_id=?3
AND c.deleted_ms IS NULL AND p.retired=0 AND w.retired=0
AND NOT EXISTS(SELECT 1 FROM conversation_project b WHERE b.owner_id=c.owner_id AND b.conversation_id=c.conversation_id)
AND NOT EXISTS(SELECT 1 FROM conversation_session s WHERE s.owner_id=c.owner_id AND s.conversation_id=c.conversation_id)
ON CONFLICT(owner_id,conversation_id) DO NOTHING;
