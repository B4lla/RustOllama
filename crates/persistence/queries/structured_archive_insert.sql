INSERT INTO structured_archive(owner_id,conversation_id,run_id,workspace_id,project_id,generation,digest,payload,updated_ms)
SELECT l.owner_id,?3,?4,?5,?6,1,?7,?8,?9
FROM local_owner l JOIN run_session b ON b.owner_id=l.owner_id AND b.run_id=?4
JOIN conversation_session s USING(owner_id,session_id)
JOIN conversation c USING(owner_id,conversation_id)
JOIN run r USING(owner_id,run_id)
JOIN owner_workspace w ON w.owner_id=l.owner_id AND w.workspace_id=?5
LEFT JOIN conversation_project cp ON cp.owner_id=c.owner_id AND cp.conversation_id=c.conversation_id
LEFT JOIN owner_project p ON p.owner_id=cp.owner_id AND p.project_id=cp.project_id
WHERE l.singleton=1 AND l.linux_uid=?1 AND l.owner_id=?2 AND c.conversation_id=?3
 AND c.deleted_ms IS NULL AND ?9>=r.created_ms
 AND cp.project_id IS ?6 AND (cp.project_id IS NULL OR p.workspace_id=?5)
 AND NOT EXISTS (SELECT 1 FROM structured_archive a WHERE a.owner_id=l.owner_id AND a.run_id=?4)
RETURNING generation;
