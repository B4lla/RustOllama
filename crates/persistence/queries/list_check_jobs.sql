-- Stable keyset by immutable primary key, independent of execution order.
SELECT job_id,state,created_ms,updated_ms,started_ms FROM maintenance_job
WHERE job_id > ?1 ORDER BY job_id LIMIT ?2;
