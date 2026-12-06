-- Historical v5/v11 fixture query only; current runtime uses claim_due_check_job.sql.
UPDATE maintenance_job SET state='running', started_ms=max(updated_ms,?1), updated_ms=max(updated_ms,?1)
WHERE job_id=?2 AND kind='integrity_check' AND state='queued'
  AND NOT EXISTS (SELECT 1 FROM maintenance_job WHERE state='running');
