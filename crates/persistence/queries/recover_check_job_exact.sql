UPDATE maintenance_job
SET state = 'unknown', updated_ms = max(updated_ms, ?1)
WHERE job_id = ?2 AND kind = 'integrity_check' AND state = 'running'
  AND started_ms = ?3 AND updated_ms = ?4
  AND ?5 = (SELECT max(seq) FROM maintenance_history WHERE job_id = ?2)
  AND NOT EXISTS (SELECT 1 FROM maintenance_history_invalid WHERE job_id = ?2);
