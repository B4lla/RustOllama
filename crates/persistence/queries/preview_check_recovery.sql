SELECT j.started_ms, j.updated_ms,
       (SELECT max(h.seq) FROM maintenance_history h WHERE h.job_id = j.job_id),
       EXISTS(SELECT 1 FROM maintenance_history_invalid i WHERE i.job_id = j.job_id)
FROM maintenance_job j
WHERE j.job_id = ?1 AND j.kind = 'integrity_check' AND j.state = 'running';
