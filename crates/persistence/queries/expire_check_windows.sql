-- Once observed expired, record the terminal cancellation through the existing journal.
UPDATE maintenance_job SET state='cancelled', updated_ms=max(updated_ms,?1)
WHERE job_id IN (
    SELECT j.job_id FROM maintenance_window w JOIN maintenance_job j ON j.job_id=w.job_id
    WHERE j.state='queued' AND w.expires_ms<=?1
    ORDER BY w.expires_ms,j.job_id LIMIT 128
);
