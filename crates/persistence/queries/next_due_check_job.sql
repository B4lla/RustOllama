-- Only trusted offline/worker callers under the instance lease. Half-open UTC window.
SELECT j.job_id FROM maintenance_job j LEFT JOIN maintenance_window w ON w.job_id=j.job_id
WHERE j.kind='integrity_check' AND j.state='queued'
  AND (w.job_id IS NULL OR (?1>=w.not_before_ms AND ?1<w.expires_ms AND max(j.updated_ms,?1)<w.expires_ms))
  AND NOT EXISTS (SELECT 1 FROM maintenance_job WHERE state='running')
ORDER BY j.created_ms, j.job_id LIMIT 1;
