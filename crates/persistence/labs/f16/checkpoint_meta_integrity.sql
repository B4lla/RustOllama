-- Compare all metadata with authoritative checkpoint and latest events.
SELECT EXISTS(SELECT * FROM scheduler_lab_actual_meta EXCEPT SELECT * FROM scheduler_lab_expected_meta)
OR EXISTS(SELECT * FROM scheduler_lab_expected_meta EXCEPT SELECT * FROM scheduler_lab_actual_meta)
OR (SELECT count(*) FROM scheduler_lab_meta_boundary)<>1
OR EXISTS(
    SELECT 1 FROM scheduler_lab_actual_meta m WHERE m.record IS NOT (
        SELECT e.record FROM scheduler_lab_meta_event e
        WHERE e.kind=m.kind AND e.job_id=m.job_id AND e.entity_id=m.entity_id
        ORDER BY e.generation DESC LIMIT 1
    )
)
OR EXISTS(
    SELECT 1 FROM scheduler_lab_meta_event e
    WHERE NOT EXISTS(SELECT 1 FROM scheduler_lab_actual_meta m
        WHERE m.kind=e.kind AND m.job_id=e.job_id AND m.entity_id=e.entity_id)
    OR e.baseline<>(e.generation IS (SELECT baseline_generation FROM scheduler_lab_meta_boundary))
    OR e.generation<coalesce((SELECT baseline_generation FROM scheduler_lab_meta_boundary),0)
)
OR EXISTS(
    SELECT 1 FROM scheduler_lab_generation g
    WHERE g.generation>coalesce((SELECT baseline_generation FROM scheduler_lab_meta_boundary),0)
    AND NOT EXISTS(SELECT 1 FROM scheduler_lab_operation_detail d WHERE d.generation=g.generation)
)
OR EXISTS(
    SELECT 1 FROM scheduler_lab_operation_detail d
    WHERE d.generation<=coalesce((SELECT baseline_generation FROM scheduler_lab_meta_boundary),0)
)
OR EXISTS(
    SELECT 1 FROM scheduler_lab_operation_detail d JOIN scheduler_lab_generation g USING(generation)
    WHERE g.operation<>CASE d.detail
            WHEN 'replace_pending' THEN 'register'
            WHEN 'register_calendar' THEN 'register'
            WHEN 'replace_calendar' THEN 'register'
            WHEN 'extend_horizon' THEN 'register'
            WHEN 'recover_missed' THEN 'register'
            WHEN 'enable_coordinator' THEN 'register'
            WHEN 'drain' THEN 'pause'
            WHEN 'resume_coordinator' THEN 'pause'
            WHEN 'worker_lost' THEN 'advance'
            WHEN 'claim_selected' THEN 'claim'
            WHEN 'enable_control' THEN 'register'
            WHEN 'add_grant_ref' THEN 'register'
            WHEN 'revoke_grant_ref' THEN 'cancel'
            WHEN 'controlled_claim' THEN 'claim'
            WHEN 'observe_control' THEN 'advance'
            WHEN 'controlled_start' THEN 'start'
            WHEN 'controlled_heartbeat' THEN 'renew'
            WHEN 'controlled_reject' THEN 'reject_before_dispatch'
            WHEN 'controlled_reconcile' THEN 'reconcile'
            ELSE d.detail END
);
