INSERT INTO maintenance_job(job_id,kind,state,created_ms,updated_ms)
VALUES(?,'integrity_check','queued',?,?)
ON CONFLICT(job_id) DO NOTHING;
