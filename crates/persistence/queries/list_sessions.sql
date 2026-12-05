SELECT s.session_id,s.conversation_id,s.created_ms,s.closed_ms
FROM conversation_session s JOIN local_owner o ON o.owner_id=s.owner_id
WHERE o.singleton=1 AND o.linux_uid=?1 AND s.session_id>?2
ORDER BY s.session_id LIMIT ?3;
