UPDATE conversation SET deleted_ms=max(?3,created_ms,coalesce((SELECT m.created_ms FROM conversation_message m WHERE m.owner_id=conversation.owner_id AND m.conversation_id=conversation.conversation_id ORDER BY m.seq DESC LIMIT 1),0))
WHERE owner_id=(SELECT owner_id FROM local_owner WHERE singleton=1 AND linux_uid=?1)
AND conversation_id=?2 AND deleted_ms IS NULL;
