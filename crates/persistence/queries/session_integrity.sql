SELECT count(*) FROM conversation_session s LEFT JOIN conversation c
ON c.owner_id=s.owner_id AND c.conversation_id=s.conversation_id
WHERE c.conversation_id IS NULL OR s.created_ms<c.created_ms
OR (c.deleted_ms IS NOT NULL AND (s.closed_ms IS NULL OR s.closed_ms>c.deleted_ms));
