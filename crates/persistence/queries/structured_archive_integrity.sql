SELECT count(*) FROM structured_archive a
LEFT JOIN conversation c USING(owner_id,conversation_id)
LEFT JOIN run_session b USING(owner_id,run_id)
LEFT JOIN conversation_session s USING(owner_id,session_id)
LEFT JOIN run r USING(owner_id,run_id)
LEFT JOIN owner_workspace w ON w.owner_id=a.owner_id AND w.workspace_id=a.workspace_id
LEFT JOIN conversation_project cp ON cp.owner_id=a.owner_id AND cp.conversation_id=a.conversation_id
LEFT JOIN owner_project p ON p.owner_id=cp.owner_id AND p.project_id=cp.project_id
WHERE c.conversation_id IS NULL OR c.deleted_ms IS NOT NULL OR b.run_id IS NULL
 OR s.conversation_id IS NOT a.conversation_id OR r.run_id IS NULL OR a.updated_ms<r.created_ms
 OR w.workspace_id IS NULL OR cp.project_id IS NOT a.project_id
 OR (cp.project_id IS NOT NULL AND p.workspace_id IS NOT a.workspace_id);
