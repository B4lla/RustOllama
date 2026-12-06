-- The maximum legal history is three rows. Caller rejects missing or invalid
-- histories inside the same read transaction, rather than silently truncating.
SELECT seq,source,state,recorded_ms,started_ms FROM maintenance_history
WHERE job_id=? ORDER BY seq LIMIT 4;
