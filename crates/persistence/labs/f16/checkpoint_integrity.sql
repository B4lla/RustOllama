-- Semantic projection agreement, not cryptographic authenticity or complete forensic audit.
SELECT EXISTS(
    SELECT job_id,revision,paused FROM scheduler_lab_job
    EXCEPT SELECT job_id,revision,paused FROM scheduler_lab_expected_job
) OR EXISTS(
    SELECT job_id,revision,paused FROM scheduler_lab_expected_job
    EXCEPT SELECT job_id,revision,paused FROM scheduler_lab_job
) OR EXISTS(
    SELECT job_id,revision,configuration FROM scheduler_lab_revision
    EXCEPT SELECT job_id,revision,configuration FROM scheduler_lab_expected_job
) OR EXISTS(
    SELECT job_id,revision,configuration FROM scheduler_lab_expected_job
    EXCEPT SELECT job_id,revision,configuration FROM scheduler_lab_revision
) OR EXISTS(
    SELECT job_id,due_ms,latest_start_ms,state,attempt,record FROM scheduler_lab_occurrence
    EXCEPT SELECT job_id,due_ms,latest_start_ms,state,attempt,record FROM scheduler_lab_expected_occurrence
) OR EXISTS(
    SELECT job_id,due_ms,latest_start_ms,state,attempt,record FROM scheduler_lab_expected_occurrence
    EXCEPT SELECT job_id,due_ms,latest_start_ms,state,attempt,record FROM scheduler_lab_occurrence
) OR EXISTS(
    SELECT 1 FROM scheduler_lab_job j WHERE j.paused IS NOT (
        SELECT paused FROM scheduler_lab_job_event h WHERE h.job_id=j.job_id ORDER BY generation DESC LIMIT 1
    )
) OR EXISTS(
    SELECT 1 FROM scheduler_lab_occurrence o WHERE NOT EXISTS(
        SELECT 1 FROM scheduler_lab_occurrence_event h WHERE h.job_id=o.job_id AND h.due_ms=o.due_ms
        AND h.generation=(SELECT max(generation) FROM scheduler_lab_occurrence_event
                          WHERE job_id=o.job_id AND due_ms=o.due_ms)
        AND h.state=o.state AND h.attempt=o.attempt AND h.record=o.record
    )
) OR EXISTS(
    SELECT 1 FROM scheduler_lab_expected_occurrence e WHERE e.attempt>0 AND NOT EXISTS(
        SELECT 1 FROM scheduler_lab_attempt a WHERE a.job_id=e.job_id AND a.due_ms=e.due_ms
        AND a.attempt=e.attempt AND (e.worker IS NULL OR a.worker=e.worker)
    )
) OR EXISTS(
    SELECT 1 FROM scheduler_lab_attempt a JOIN scheduler_lab_occurrence o USING(job_id,due_ms)
    WHERE a.attempt>o.attempt
) OR EXISTS(
    SELECT 1 FROM scheduler_lab_attempt a
    WHERE a.baseline=0 AND a.attempt>1 AND NOT EXISTS(
        SELECT 1 FROM scheduler_lab_attempt p WHERE p.job_id=a.job_id AND p.due_ms=a.due_ms AND p.attempt=a.attempt-1
    )
) OR EXISTS(
    SELECT 1 FROM scheduler_lab_generation g WHERE
        (g.generation=(SELECT min(generation) FROM scheduler_lab_generation)) <> (g.source IN ('baseline','initial'))
);
