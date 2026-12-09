-- Same eligibility and ordering as next_due_check_job.sql. No state changes.
WITH queued AS (
    SELECT j.job_id,j.created_ms,w.not_before_ms,w.expires_ms,
        CASE WHEN w.job_id IS NULL THEN 'ready'
             WHEN ?1 < w.not_before_ms THEN 'future'
             WHEN ?1 >= w.expires_ms THEN 'expired'
             ELSE 'ready' END AS eligibility
    FROM maintenance_job j LEFT JOIN maintenance_window w ON w.job_id=j.job_id
    WHERE j.kind='integrity_check' AND j.state='queued'
), active AS (
    SELECT count(*) AS running FROM maintenance_job WHERE state='running'
)
SELECT
    (SELECT count(*) FROM queued WHERE eligibility='ready'),
    (SELECT count(*) FROM queued WHERE eligibility='future'),
    (SELECT count(*) FROM queued WHERE eligibility='expired'),
    active.running,
    CASE WHEN active.running=0 THEN
        (SELECT job_id FROM queued WHERE eligibility='ready' ORDER BY created_ms,job_id LIMIT 1)
    END,
    (SELECT min(not_before_ms) FROM queued WHERE eligibility='future')
FROM active;
