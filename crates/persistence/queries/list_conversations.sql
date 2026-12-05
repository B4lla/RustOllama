SELECT c.conversation_id,c.created_ms FROM local_owner l JOIN conversation c ON c.owner_id=l.owner_id
WHERE l.singleton=1 AND l.linux_uid=?1 AND c.deleted_ms IS NULL AND c.conversation_id>?2
ORDER BY c.conversation_id LIMIT ?3;
