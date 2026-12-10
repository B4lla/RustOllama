-- Immutable logical archive rows. Composite key is (generation, kind, job, due, entity, attempt).
-- No current mutable rows, plaintext prompt, provider credentials or deletion.
SELECT g.generation,0 AS kind,'' AS job_id,-1 AS due_ms,'' AS entity_id,0 AS attempt,
       json_object('source',g.source,'operation',g.operation,'detail',d.detail,'rejection',g.rejection,
                   'observed_ms',g.observed_ms,'clock_blocked',g.clock_blocked,'checkpoint_sha256',lower(hex(g.digest))) AS record
FROM scheduler_lab_generation g LEFT JOIN scheduler_lab_operation_detail d USING(generation)
UNION ALL SELECT j.first_generation,1,j.job_id,-1,'',0,r.configuration
FROM scheduler_lab_revision r JOIN scheduler_lab_job j USING(job_id)
UNION ALL SELECT generation,2,job_id,-1,'',0,json_object('paused',paused)
FROM scheduler_lab_job_event
UNION ALL SELECT generation,3,job_id,due_ms,'',attempt,record
FROM scheduler_lab_occurrence_event
UNION ALL SELECT first_generation,4,job_id,due_ms,'',attempt,json_object('worker',worker,'baseline',baseline)
FROM scheduler_lab_attempt
UNION ALL SELECT generation,5,job_id,-1,kind||':'||entity_id,0,json_object('baseline',baseline,'record',json(record))
FROM scheduler_lab_meta_event
