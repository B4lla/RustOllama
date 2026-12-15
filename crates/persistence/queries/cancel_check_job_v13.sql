UPDATE maintenance_job SET state='cancelled', updated_ms=max(updated_ms,?1), cancel_reason='operator'
WHERE job_id=?2 AND state='queued';
