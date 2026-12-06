-- Metadata only, including retained terminal identities. No messages or paths.
-- The caller checks owner, exact schema, completeness and the defensive cap.
SELECT 'conversation',owner_id,conversation_id,'',created_ms,deleted_ms FROM conversation WHERE deleted_ms IS NOT NULL
UNION ALL SELECT 'session',owner_id,session_id,conversation_id,created_ms,closed_ms FROM conversation_session WHERE closed_ms IS NOT NULL
UNION ALL SELECT 'project',owner_id,project_id,workspace_id,0,0 FROM owner_project WHERE retired=1
UNION ALL SELECT 'workspace',owner_id,workspace_id,'',0,0 FROM owner_workspace WHERE retired=1
UNION ALL SELECT 'grant',owner_id,client_id,run_id,0,0 FROM replay_grant WHERE revoked=1
LIMIT ?;
