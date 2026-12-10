SELECT h.recorded_ms
FROM maintenance_history h
JOIN maintenance_job j ON j.job_id = h.job_id
WHERE h.job_id = ?1 AND h.seq = ?2 AND h.started_ms = ?3
  AND h.state = 'unknown' AND h.source = 'transition'
  AND j.kind = 'integrity_check' AND j.state = 'unknown'
  AND j.started_ms = ?3 AND j.updated_ms = h.recorded_ms
  AND NOT EXISTS (SELECT 1 FROM maintenance_history_invalid WHERE job_id = ?1);
