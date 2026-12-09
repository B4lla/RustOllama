-- Run AFTER writing proposed checkpoint, BEFORE mutating projection.
-- Existing identities/configuration/calendars cannot disappear or change.
SELECT EXISTS(
    SELECT 1 FROM scheduler_lab_job j LEFT JOIN scheduler_lab_expected_job e USING(job_id)
    WHERE e.job_id IS NULL OR e.revision<>j.revision
) OR EXISTS(
    SELECT 1 FROM scheduler_lab_revision r JOIN scheduler_lab_expected_job e USING(job_id)
    WHERE r.revision<>e.revision OR r.configuration<>e.configuration
) OR EXISTS(
    SELECT 1 FROM scheduler_lab_occurrence o
    LEFT JOIN scheduler_lab_expected_occurrence e USING(job_id,due_ms)
    WHERE e.job_id IS NULL OR e.latest_start_ms<>o.latest_start_ms
) OR EXISTS(
    SELECT 1 FROM scheduler_lab_expected_occurrence e
    LEFT JOIN scheduler_lab_occurrence o USING(job_id,due_ms)
    WHERE o.job_id IS NULL AND e.attempt<>0
      AND (SELECT source FROM scheduler_lab_generation ORDER BY generation DESC LIMIT 1)<>'baseline'
);
