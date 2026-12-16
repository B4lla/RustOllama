-- Run only after inserting the generation and verifying projection guard.
INSERT INTO scheduler_lab_job(job_id,revision,paused,first_generation)
SELECT job_id,revision,paused,(SELECT max(generation) FROM scheduler_lab_generation)
FROM scheduler_lab_expected_job WHERE true
ON CONFLICT(job_id) DO UPDATE SET paused=excluded.paused WHERE paused<>excluded.paused;

INSERT INTO scheduler_lab_revision(job_id,revision,configuration)
SELECT job_id,revision,configuration FROM scheduler_lab_expected_job WHERE true
ON CONFLICT(job_id,revision) DO NOTHING;

INSERT INTO scheduler_lab_occurrence(job_id,due_ms,latest_start_ms,state,attempt,record)
SELECT job_id,due_ms,latest_start_ms,state,attempt,record FROM scheduler_lab_expected_occurrence WHERE true
ON CONFLICT(job_id,due_ms) DO UPDATE SET state=excluded.state,attempt=excluded.attempt,record=excluded.record
WHERE scheduler_lab_occurrence.record<>excluded.record;

INSERT INTO scheduler_lab_attempt(job_id,due_ms,attempt,worker,first_generation,baseline)
SELECT e.job_id,e.due_ms,e.attempt,e.worker,g.generation,g.source='baseline'
FROM scheduler_lab_expected_occurrence e
JOIN scheduler_lab_generation g ON g.generation=(SELECT max(generation) FROM scheduler_lab_generation)
WHERE e.attempt>0 AND NOT EXISTS(
    SELECT 1 FROM scheduler_lab_attempt a WHERE a.job_id=e.job_id AND a.due_ms=e.due_ms AND a.attempt=e.attempt
);

INSERT INTO scheduler_lab_job_event(job_id,generation,paused)
SELECT j.job_id,(SELECT max(generation) FROM scheduler_lab_generation),j.paused
FROM scheduler_lab_job j
WHERE j.paused IS NOT (
    SELECT paused FROM scheduler_lab_job_event h WHERE h.job_id=j.job_id ORDER BY generation DESC LIMIT 1
);

INSERT INTO scheduler_lab_occurrence_event(job_id,due_ms,generation,state,attempt,record)
SELECT o.job_id,o.due_ms,(SELECT max(generation) FROM scheduler_lab_generation),o.state,o.attempt,o.record
FROM scheduler_lab_occurrence o
WHERE o.record IS NOT (
    SELECT record FROM scheduler_lab_occurrence_event h WHERE h.job_id=o.job_id AND h.due_ms=o.due_ms
    ORDER BY generation DESC LIMIT 1
);
