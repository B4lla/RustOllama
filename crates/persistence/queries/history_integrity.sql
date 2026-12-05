SELECT EXISTS(SELECT 1 FROM conversation_message m JOIN conversation c USING(owner_id,conversation_id)
WHERE c.deleted_ms IS NOT NULL OR m.created_ms<c.created_ms OR (m.seq>1 AND NOT EXISTS (
 SELECT 1 FROM conversation_message p WHERE p.owner_id=m.owner_id AND p.conversation_id=m.conversation_id AND p.seq=m.seq-1 AND p.created_ms<=m.created_ms)))
