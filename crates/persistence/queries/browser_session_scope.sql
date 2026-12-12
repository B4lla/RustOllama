SELECT s.owner_id,s.conversation_id,p.workspace_id,p.project_id
FROM conversation_session s
JOIN local_owner l ON l.owner_id=s.owner_id
JOIN conversation c ON c.owner_id=s.owner_id AND c.conversation_id=s.conversation_id
JOIN conversation_project b ON b.owner_id=c.owner_id AND b.conversation_id=c.conversation_id
JOIN owner_project p ON p.owner_id=b.owner_id AND p.project_id=b.project_id
JOIN owner_workspace w ON w.owner_id=p.owner_id AND w.workspace_id=p.workspace_id
WHERE l.singleton=1 AND l.linux_uid=?1 AND s.session_id=?2
AND s.closed_ms IS NULL AND c.deleted_ms IS NULL AND p.retired=0 AND w.retired=0;
