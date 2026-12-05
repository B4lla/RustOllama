UPDATE maintenance_job SET state=?1, updated_ms=max(updated_ms,?2)
WHERE job_id=?3 AND state='running' AND started_ms=?4 AND ?1 IN ('passed','failed');
