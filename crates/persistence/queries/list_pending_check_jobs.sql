-- Bounded keyset over durable queued records; observation, not dispatch.
SELECT job_id,state,created_ms,updated_ms,started_ms FROM maintenance_job
WHERE state='queued' AND kind='integrity_check' AND job_id > ?1
ORDER BY job_id LIMIT ?2;
