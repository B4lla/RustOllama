SELECT a.generation,a.digest,a.payload,a.updated_ms FROM structured_archive a
JOIN local_owner l USING(owner_id) JOIN conversation c USING(owner_id,conversation_id)
WHERE l.singleton=1 AND l.linux_uid=?1 AND l.owner_id=?2 AND a.conversation_id=?3
 AND a.run_id=?4 AND a.workspace_id=?5 AND a.project_id IS ?6 AND c.deleted_ms IS NULL;
