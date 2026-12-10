SELECT m.seq
FROM local_owner l JOIN conversation c USING(owner_id)
JOIN conversation_message m USING(owner_id,conversation_id)
WHERE l.singleton=1 AND l.linux_uid=?1 AND c.conversation_id=?2 AND c.deleted_ms IS NULL
AND m.message_id=?3 AND m.role=?4 AND m.body=?5;
