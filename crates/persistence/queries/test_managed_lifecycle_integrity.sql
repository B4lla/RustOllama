SELECT
 (SELECT count(*) FROM test_managed_attempt m JOIN test_job_attempt a USING(owner_id,job_id)
 JOIN test_job j USING(owner_id,job_id) JOIN workspace_manifest_binding b ON b.owner_id=j.owner_id AND b.workspace_id=j.workspace_id AND b.revision_id=j.revision_id
 WHERE m.recorded_ms<>a.reserved_ms OR m.root_id<>b.root_id OR m.root_revision<>b.root_revision
 OR NOT EXISTS(SELECT 1 FROM test_job_event e WHERE e.owner_id=m.owner_id AND e.job_id=m.job_id AND e.seq=1 AND e.state='reserved' AND e.recorded_ms=m.recorded_ms))
 + (SELECT count(*) FROM test_managed_attempt m JOIN test_job_attempt a USING(owner_id,job_id) JOIN test_job_status z USING(owner_id,job_id)
 JOIN resource_lease l ON l.owner_id=a.owner_id AND l.lease_id=a.lease_id JOIN workspace_snapshot_lease w ON w.owner_id=a.owner_id AND w.snapshot_id=a.snapshot_id
 LEFT JOIN test_managed_stop s USING(owner_id,job_id)
 WHERE (s.job_id IS NULL AND (l.released_ms IS NOT NULL OR w.released_ms IS NOT NULL OR z.state IN ('completed','failed','cancelled')))
 OR (s.job_id IS NOT NULL AND (l.released_ms IS NOT s.recorded_ms OR w.released_ms IS NOT s.recorded_ms OR l.release_evidence IS NOT s.resource_evidence OR w.release_evidence IS NOT s.snapshot_evidence OR z.state<>s.outcome
 OR NOT EXISTS(SELECT 1 FROM test_job_event e WHERE e.owner_id=s.owner_id AND e.job_id=s.job_id AND e.state=s.outcome AND e.recorded_ms=s.recorded_ms AND e.evidence_hash=s.outcome_evidence))));
