INSERT INTO scheduler_lab_calendar(job_id,record)
SELECT job_id,record FROM scheduler_lab_expected_meta WHERE kind='calendar'
ON CONFLICT(job_id) DO UPDATE SET record=excluded.record WHERE scheduler_lab_calendar.record<>excluded.record;

INSERT INTO scheduler_lab_lineage(job_id,record)
SELECT job_id,record FROM scheduler_lab_expected_meta WHERE kind='lineage'
ON CONFLICT(job_id) DO UPDATE SET record=excluded.record WHERE scheduler_lab_lineage.record<>excluded.record;

INSERT INTO scheduler_lab_control(job_id,record)
SELECT job_id,record FROM scheduler_lab_expected_meta WHERE kind='control'
ON CONFLICT(job_id) DO UPDATE SET record=excluded.record WHERE scheduler_lab_control.record<>excluded.record;

INSERT INTO scheduler_lab_grant(job_id,entity_id,record)
SELECT job_id,entity_id,record FROM scheduler_lab_expected_meta WHERE kind='grant'
ON CONFLICT(job_id,entity_id) DO UPDATE SET record=excluded.record WHERE scheduler_lab_grant.record<>excluded.record;

INSERT INTO scheduler_lab_shared(entity_id,record)
SELECT entity_id,record FROM scheduler_lab_expected_meta WHERE kind='shared'
ON CONFLICT(entity_id) DO UPDATE SET record=excluded.record WHERE scheduler_lab_shared.record<>excluded.record;

INSERT INTO scheduler_lab_meta_event(kind,job_id,entity_id,generation,baseline,record)
SELECT m.kind,m.job_id,m.entity_id,g.generation,
       g.generation IS (SELECT baseline_generation FROM scheduler_lab_meta_boundary WHERE singleton=1),
       m.record
FROM scheduler_lab_actual_meta m
JOIN scheduler_lab_generation g ON g.generation=(SELECT max(generation) FROM scheduler_lab_generation)
WHERE m.record IS NOT (
    SELECT e.record FROM scheduler_lab_meta_event e
    WHERE e.kind=m.kind AND e.job_id=m.job_id AND e.entity_id=m.entity_id
    ORDER BY e.generation DESC LIMIT 1
);
