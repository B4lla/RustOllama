SELECT b.session_id,s.conversation_id,p.workspace_id,p.project_id FROM run_session b
JOIN local_owner l USING(owner_id) JOIN conversation_session s USING(owner_id,session_id)
LEFT JOIN conversation_project cp ON cp.owner_id=s.owner_id AND cp.conversation_id=s.conversation_id
LEFT JOIN owner_project p ON p.owner_id=cp.owner_id AND p.project_id=cp.project_id
WHERE l.singleton=1 AND l.linux_uid=?1 AND b.run_id=?2;
