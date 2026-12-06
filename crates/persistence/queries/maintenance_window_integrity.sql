SELECT count(*) FROM maintenance_window w LEFT JOIN maintenance_job j ON j.job_id=w.job_id
WHERE j.job_id IS NULL OR w.not_before_ms<j.created_ms OR w.expires_ms<=w.not_before_ms
   OR (j.started_ms IS NOT NULL AND (j.started_ms<w.not_before_ms OR j.started_ms>=w.expires_ms));
