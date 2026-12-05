UPDATE conversation_session SET closed_ms=max(?3,created_ms)
WHERE owner_id=(SELECT owner_id FROM local_owner WHERE singleton=1 AND linux_uid=?1)
AND session_id=?2 AND closed_ms IS NULL;
