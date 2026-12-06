-- Bounded, owner-scoped run projection including immutable session reference.
-- Journal integrity is independently checked before this inventory is read.
SELECT r.run_id,r.correlation_id,r.state,r.created_ms,r.last_ms,r.last_seq,b.session_id
FROM run r LEFT JOIN run_session b USING(owner_id,run_id)
ORDER BY r.run_id LIMIT ?;
