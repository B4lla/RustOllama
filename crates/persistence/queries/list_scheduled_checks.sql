-- Include terminal windows, ordered by immutable ID; unscheduled jobs excluded.
SELECT j.job_id,j.state,j.created_ms,j.updated_ms,j.started_ms,w.not_before_ms,w.expires_ms
FROM maintenance_window w JOIN maintenance_job j ON j.job_id=w.job_id
WHERE w.job_id>?1 ORDER BY w.job_id LIMIT ?2;
