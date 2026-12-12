-- Fixed maintenance jobs are instance-local, not owner-authenticated. Compare
-- separately from owner tombstones and reject over-limit inventories.
SELECT job_id,state,created_ms,updated_ms,started_ms,cancel_reason
FROM maintenance_job ORDER BY job_id LIMIT ?;
