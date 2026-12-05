SELECT state,created_ms,updated_ms,started_ms FROM maintenance_job WHERE job_id=? AND kind='integrity_check';
