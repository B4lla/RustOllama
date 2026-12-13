INSERT INTO conversation_title(owner_id,conversation_id,title)
SELECT c.owner_id,c.conversation_id,?3
FROM local_owner l JOIN conversation c USING(owner_id)
WHERE l.singleton=1 AND l.linux_uid=?1 AND c.conversation_id=?2 AND c.deleted_ms IS NULL
ON CONFLICT(owner_id,conversation_id) DO UPDATE SET title=excluded.title;
