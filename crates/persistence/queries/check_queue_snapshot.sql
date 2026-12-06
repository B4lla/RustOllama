-- One read-only partition at ?1, in the same transaction as next_due_check_job.
-- Ordinary jobs are eligible regardless of creation timestamp, matching selection.
SELECT count(*),
       coalesce(sum(CASE WHEN w.job_id IS NULL OR (?1>=w.not_before_ms AND ?1<w.expires_ms) THEN 1 ELSE 0 END),0),
       coalesce(sum(CASE WHEN w.not_before_ms>?1 THEN 1 ELSE 0 END),0),
       coalesce(sum(CASE WHEN w.expires_ms<=?1 THEN 1 ELSE 0 END),0),
       (SELECT count(*) FROM maintenance_job WHERE state='running'),
       min(CASE WHEN w.not_before_ms>?1 THEN w.not_before_ms END)
FROM maintenance_job j LEFT JOIN maintenance_window w ON w.job_id=j.job_id
WHERE j.state='queued' AND j.kind='integrity_check';
