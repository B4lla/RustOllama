UPDATE maintenance_job SET state='running', started_ms=max(updated_ms,?1), updated_ms=max(updated_ms,?1)
WHERE job_id=?2 AND kind='integrity_check' AND state='queued'
  AND NOT EXISTS (SELECT 1 FROM maintenance_window w WHERE w.job_id=?2
    AND (?1<w.not_before_ms OR ?1>=w.expires_ms OR max(maintenance_job.updated_ms,?1)>=w.expires_ms))
  AND NOT EXISTS (SELECT 1 FROM maintenance_job WHERE state='running');
