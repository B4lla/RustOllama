SELECT m.seq,m.message_id,m.role,m.body,m.created_ms FROM local_owner l
JOIN conversation c ON c.owner_id=l.owner_id
JOIN conversation_message m ON m.owner_id=c.owner_id AND m.conversation_id=c.conversation_id
WHERE l.singleton=1 AND l.linux_uid=?1 AND c.conversation_id=?2
 AND c.deleted_ms IS NULL AND m.seq=?3 AND length(CAST(m.body AS BLOB)) BETWEEN 1 AND ?4;
