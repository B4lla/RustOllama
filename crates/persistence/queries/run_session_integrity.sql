SELECT count(*) FROM run_session b LEFT JOIN run r USING(owner_id,run_id)
LEFT JOIN conversation_session s USING(owner_id,session_id)
WHERE r.run_id IS NULL OR s.session_id IS NULL OR r.created_ms<s.created_ms
OR (s.closed_ms IS NOT NULL AND (r.state NOT IN ('completed','failed','cancelled','interrupted') OR r.last_ms>s.closed_ms));
