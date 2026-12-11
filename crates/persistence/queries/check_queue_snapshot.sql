-- Counts and candidate from the same SQLite statement and UTC observation.
WITH queue AS (
    SELECT j.job_id,j.created_ms,w.not_before_ms,
        CASE WHEN w.job_id IS NULL THEN 'unscheduled'
             WHEN ?1<w.not_before_ms THEN 'future'
             WHEN ?1>=w.expires_ms THEN 'expired'
             WHEN max(j.updated_ms,?1)<w.expires_ms THEN 'due'
             ELSE 'invalid' END AS eligibility
    FROM maintenance_job j LEFT JOIN maintenance_window w ON w.job_id=j.job_id
    WHERE j.state='queued' AND j.kind='integrity_check'
), active AS (
    SELECT count(*) AS running FROM maintenance_job WHERE state='running'
)
SELECT count(queue.job_id), active.running,
    count(*) FILTER (WHERE eligibility='unscheduled'),
    count(*) FILTER (WHERE eligibility='due'),
    count(*) FILTER (WHERE eligibility='future'),
    count(*) FILTER (WHERE eligibility='expired'),
    min(not_before_ms) FILTER (WHERE eligibility='future'),
    CASE WHEN active.running=0 THEN (
        SELECT job_id FROM queue WHERE eligibility IN ('unscheduled','due')
        ORDER BY created_ms,job_id LIMIT 1
    ) END
FROM active LEFT JOIN queue ON 1=1
GROUP BY active.running;
