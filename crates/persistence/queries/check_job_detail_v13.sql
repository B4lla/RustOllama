SELECT j.job_id,j.state,j.created_ms,j.updated_ms,j.started_ms,w.not_before_ms,w.expires_ms,j.cancel_reason
FROM maintenance_job j LEFT JOIN maintenance_window w ON w.job_id=j.job_id
WHERE j.kind='integrity_check' AND j.job_id=?1;
