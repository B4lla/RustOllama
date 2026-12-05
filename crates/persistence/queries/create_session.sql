INSERT INTO conversation_session(owner_id,session_id,conversation_id,created_ms)
SELECT c.owner_id,?2,c.conversation_id,max(?4,c.created_ms)
FROM conversation c JOIN local_owner o ON o.owner_id=c.owner_id
WHERE o.singleton=1 AND o.linux_uid=?1 AND c.conversation_id=?3 AND c.deleted_ms IS NULL
ON CONFLICT(owner_id,session_id) DO NOTHING;
