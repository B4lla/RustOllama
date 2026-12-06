SELECT
 (SELECT count(*) FROM delegation_budget b JOIN run_session s USING(owner_id,run_id) JOIN run r USING(owner_id,run_id) WHERE b.session_id<>s.session_id OR b.created_ms<r.created_ms)
 +
 (SELECT count(*) FROM delegated_task t JOIN delegation_budget b USING(owner_id,run_id) WHERE t.created_ms<b.created_ms OR t.deadline_ms>b.deadline_ms OR t.ordinal>b.max_tasks
 OR (t.ordinal>1 AND NOT EXISTS(SELECT 1 FROM delegated_task p WHERE p.owner_id=t.owner_id AND p.run_id=t.run_id AND p.ordinal=t.ordinal-1)))
 +
 (SELECT count(*) FROM (SELECT t.owner_id,t.run_id FROM delegated_task t JOIN delegation_budget b USING(owner_id,run_id) GROUP BY t.owner_id,t.run_id HAVING sum(t.tokens)>min(b.token_budget)))
 +
 (SELECT count(*) FROM delegated_dependency d JOIN delegated_task a ON a.owner_id=d.owner_id AND a.run_id=d.run_id AND a.task_id=d.task_id JOIN delegated_task b ON b.owner_id=d.owner_id AND b.run_id=d.run_id AND b.task_id=d.depends_on WHERE b.ordinal>=a.ordinal)
 +
 (SELECT count(*) FROM delegated_attempt a JOIN resource_lease l ON l.owner_id=a.owner_id AND l.lease_id=a.lease_id JOIN delegated_task t USING(owner_id,run_id,task_id) JOIN delegated_task_seal z USING(owner_id,run_id,task_id)
 WHERE l.kind<>'agent' OR l.work_ref<>a.attempt_id OR a.reserved_ms<l.acquired_ms OR a.reserved_ms>=l.expires_ms OR a.reserved_ms<z.sealed_ms OR l.expires_ms>t.deadline_ms)
 +
 (SELECT count(*) FROM delegated_result a JOIN delegated_task t USING(owner_id,run_id,task_id) JOIN delegation_budget b USING(owner_id,run_id) JOIN delegated_attempt x USING(owner_id,run_id,task_id) JOIN resource_lease l ON l.owner_id=x.owner_id AND l.lease_id=x.lease_id
 WHERE a.session_id<>b.session_id OR l.released_ms IS NULL OR l.released_ms>a.recorded_ms OR l.released_ms>t.deadline_ms OR a.tokens>t.tokens OR (t.access='read_only' AND a.patch_hash IS NOT NULL))
 +
 (SELECT count(*) FROM delegated_event e JOIN delegated_task_seal z USING(owner_id,run_id,task_id) WHERE e.recorded_ms<z.sealed_ms OR (e.seq=1 AND e.state NOT IN ('reserved','blocked','cancelled')) OR (e.seq>1 AND NOT EXISTS(SELECT 1 FROM delegated_event p WHERE p.owner_id=e.owner_id AND p.run_id=e.run_id AND p.task_id=e.task_id AND p.seq=e.seq-1 AND p.recorded_ms<=e.recorded_ms AND ((p.state='reserved' AND e.state IN ('running','unknown','cancel_requested','failed','cancelled')) OR (p.state='running' AND e.state IN ('unknown','cancel_requested','awaiting_review','failed','cancelled')) OR (p.state='cancel_requested' AND e.state IN ('unknown','failed','cancelled')) OR (p.state='unknown' AND e.state IN ('failed','cancelled')) OR (p.state='awaiting_review' AND e.state IN ('accepted','rejected'))))) OR (e.state='awaiting_review' AND NOT EXISTS(SELECT 1 FROM delegated_result r WHERE r.owner_id=e.owner_id AND r.run_id=e.run_id AND r.task_id=e.task_id AND r.recorded_ms<=e.recorded_ms)))
 +
 (SELECT count(*) FROM memory_consent_revision c WHERE c.revision_no>1 AND NOT EXISTS(SELECT 1 FROM memory_consent_revision p WHERE p.owner_id=c.owner_id AND p.project_id=c.project_id AND p.revision_no=c.revision_no-1 AND p.recorded_ms<=c.recorded_ms AND p.enabled<>c.enabled))
 +
 (SELECT count(*) FROM project_memory_revision m JOIN memory_consent_revision c ON c.owner_id=m.owner_id AND c.project_id=m.project_id AND c.revision_no=m.consent_no
 WHERE c.recorded_ms>m.recorded_ms OR (m.deleted=0 AND c.enabled<>1) OR (m.revision_no=1 AND m.deleted=1) OR (m.revision_no>1 AND NOT EXISTS(SELECT 1 FROM project_memory_revision p WHERE p.owner_id=m.owner_id AND p.project_id=m.project_id AND p.memory_id=m.memory_id AND p.revision_no=m.revision_no-1 AND p.deleted=0 AND p.kind=m.kind AND p.recorded_ms<=m.recorded_ms AND (m.deleted=1 OR p.consent_no=m.consent_no))));
