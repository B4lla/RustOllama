-- Only trusted offline/worker callers under the instance lease.
SELECT job_id FROM maintenance_job
WHERE kind='integrity_check' AND state='queued'
  AND NOT EXISTS (SELECT 1 FROM maintenance_job WHERE state='running')
ORDER BY created_ms, job_id LIMIT 1;
