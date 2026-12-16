SELECT
 (SELECT count(*) FROM scheduled_job j LEFT JOIN owner_preference_scope s ON s.owner_id=j.owner_id AND s.kind=j.scope_kind AND s.id=j.scope_id
 WHERE s.id IS NULL OR NOT EXISTS(SELECT 1 FROM local_owner l WHERE l.owner_id=j.owner_id)
 OR (j.deleted_ms IS NOT NULL AND EXISTS(SELECT 1 FROM scheduled_occurrence_status o WHERE o.owner_id=j.owner_id AND o.job_id=j.job_id AND o.state IN ('pending','reserved','running','cancel_requested','unknown'))))
 +
 (SELECT count(*) FROM scheduled_job_revision r JOIN scheduled_job j USING(owner_id,job_id)
 WHERE r.created_ms<j.created_ms OR (r.revision_no>1 AND NOT EXISTS(SELECT 1 FROM scheduled_job_revision p WHERE p.owner_id=r.owner_id AND p.job_id=r.job_id AND p.revision_no=r.revision_no-1 AND p.created_ms<=r.created_ms)))
 +
 (SELECT count(*) FROM scheduled_occurrence o JOIN scheduled_job_revision r USING(owner_id,job_id,revision_no)
 WHERE o.created_ms<r.created_ms OR (o.close_reason='expired' AND o.closed_ms<o.expires_ms)
 OR (o.closed_ms IS NOT NULL AND EXISTS(SELECT 1 FROM scheduled_attempt a WHERE a.owner_id=o.owner_id AND a.job_id=o.job_id AND a.due_ms=o.due_ms AND (a.state<>'released_before_dispatch' OR a.updated_ms>o.closed_ms)))
 OR (r.schedule_kind='once' AND EXISTS(SELECT 1 FROM scheduled_occurrence p WHERE p.owner_id=o.owner_id AND p.job_id=o.job_id AND p.revision_no=o.revision_no AND p.due_ms<>o.due_ms)))
 +
 (SELECT count(*) FROM scheduled_attempt a JOIN scheduled_occurrence o USING(owner_id,job_id,due_ms)
 JOIN scheduled_job_revision r USING(owner_id,job_id,revision_no)
 WHERE a.attempt_no>r.max_attempts OR a.created_ms<o.created_ms OR a.created_ms<o.due_ms OR a.created_ms>o.latest_start_ms OR a.lease_until_ms>o.expires_ms
 OR (a.attempt_no>1 AND NOT EXISTS(SELECT 1 FROM scheduled_attempt p WHERE p.owner_id=a.owner_id AND p.job_id=a.job_id AND p.due_ms=a.due_ms AND p.attempt_no=a.attempt_no-1 AND p.state='released_before_dispatch' AND p.updated_ms<=a.created_ms)));
