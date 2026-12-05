INSERT INTO conversation_message(owner_id,conversation_id,seq,message_id,role,body,created_ms)
SELECT c.owner_id,c.conversation_id,
       coalesce((SELECT max(m.seq) FROM conversation_message m WHERE m.owner_id=c.owner_id AND m.conversation_id=c.conversation_id),0)+1,
       ?3,?4,?5, max(?6,c.created_ms,coalesce((SELECT m.created_ms FROM conversation_message m WHERE m.owner_id=c.owner_id AND m.conversation_id=c.conversation_id ORDER BY m.seq DESC LIMIT 1),0))
FROM local_owner l JOIN conversation c ON c.owner_id=l.owner_id
WHERE l.singleton=1 AND l.linux_uid=?1 AND c.conversation_id=?2 AND c.deleted_ms IS NULL
ON CONFLICT(owner_id,conversation_id,message_id) DO NOTHING
RETURNING seq;
