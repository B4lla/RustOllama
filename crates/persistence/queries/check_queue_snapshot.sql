-- One observational snapshot at the caller's UTC timestamp; no dispatch.
SELECT
    count(*) FILTER (WHERE j.state='queued'),
    count(*) FILTER (WHERE j.state='running'),
    count(*) FILTER (WHERE j.state='queued' AND w.job_id IS NULL),
    count(*) FILTER (WHERE j.state='queued' AND w.job_id IS NOT NULL
        AND ?1>=w.not_before_ms AND ?1<w.expires_ms AND max(j.updated_ms,?1)<w.expires_ms),
    count(*) FILTER (WHERE j.state='queued' AND w.not_before_ms>?1),
    count(*) FILTER (WHERE j.state='queued' AND w.expires_ms<=?1),
    min(w.not_before_ms) FILTER (WHERE j.state='queued' AND w.not_before_ms>?1)
FROM maintenance_job j LEFT JOIN maintenance_window w ON w.job_id=j.job_id;
