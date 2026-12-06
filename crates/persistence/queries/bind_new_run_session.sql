INSERT INTO run_session(owner_id,run_id,session_id)
SELECT r.owner_id,r.run_id,s.session_id FROM run r JOIN local_owner l USING(owner_id)
JOIN conversation_session s ON s.owner_id=r.owner_id
JOIN conversation c ON c.owner_id=s.owner_id AND c.conversation_id=s.conversation_id
WHERE l.singleton=1 AND l.linux_uid=?1 AND r.owner_id=?2 AND r.run_id=?3 AND s.session_id=?4
AND r.state='queued' AND r.last_seq=1 AND r.created_ms>=s.created_ms
AND s.closed_ms IS NULL AND c.deleted_ms IS NULL;
