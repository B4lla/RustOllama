UPDATE conversation SET deleted_ms=max(?3,created_ms,
    coalesce((SELECT m.created_ms FROM conversation_message m WHERE m.owner_id=conversation.owner_id AND m.conversation_id=conversation.conversation_id ORDER BY m.seq DESC LIMIT 1),0),
    coalesce((SELECT max(s.closed_ms) FROM conversation_session s WHERE s.owner_id=conversation.owner_id AND s.conversation_id=conversation.conversation_id),0))
WHERE owner_id=(SELECT owner_id FROM local_owner WHERE singleton=1 AND linux_uid=?1)
AND conversation_id=?2 AND deleted_ms IS NULL
AND NOT EXISTS (SELECT 1 FROM conversation_session s WHERE s.owner_id=conversation.owner_id AND s.conversation_id=conversation.conversation_id AND s.closed_ms IS NULL);
