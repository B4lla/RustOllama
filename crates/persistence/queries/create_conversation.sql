INSERT INTO conversation(owner_id,conversation_id,created_ms)
SELECT owner_id,?2,?3 FROM local_owner WHERE singleton=1 AND linux_uid=?1
ON CONFLICT(owner_id,conversation_id) DO NOTHING;
