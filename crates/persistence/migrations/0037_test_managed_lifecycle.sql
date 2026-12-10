-- F19d: managed test attempts bind verified local inputs and declared stop.
-- Legacy v26 metadata is preserved, not silently adopted.
CREATE TABLE test_managed_attempt (
 owner_id TEXT NOT NULL, job_id TEXT NOT NULL,
 root_id TEXT NOT NULL, root_revision INTEGER NOT NULL CHECK(root_revision>0),
 pinned_hash BLOB NOT NULL CHECK(length(pinned_hash)=32),
 review_hash BLOB NOT NULL CHECK(length(review_hash)=32),
 max_inventory_age_ms INTEGER NOT NULL CHECK(max_inventory_age_ms>0),
 max_files INTEGER NOT NULL CHECK(max_files BETWEEN 1 AND 4096),
 max_file_bytes INTEGER NOT NULL CHECK(max_file_bytes>0),
 max_total_bytes INTEGER NOT NULL CHECK(max_total_bytes>0),
 max_profile_bytes INTEGER NOT NULL CHECK(max_profile_bytes BETWEEN 1 AND 65536),
 recorded_ms INTEGER NOT NULL CHECK(recorded_ms>=0),
 PRIMARY KEY(owner_id,job_id),
 FOREIGN KEY(owner_id,job_id) REFERENCES test_job_attempt(owner_id,job_id)
) STRICT;
CREATE TRIGGER test_managed_attempt_birth BEFORE INSERT ON test_managed_attempt
WHEN EXISTS(SELECT 1 FROM test_job_event e WHERE e.owner_id=NEW.owner_id AND e.job_id=NEW.job_id)
 OR NOT EXISTS(SELECT 1 FROM test_job_attempt a JOIN test_job j USING(owner_id,job_id)
 JOIN workspace_manifest_binding b ON b.owner_id=j.owner_id AND b.workspace_id=j.workspace_id AND b.revision_id=j.revision_id AND b.project_id=j.project_id
 JOIN project_root_revision r ON r.owner_id=b.owner_id AND r.project_id=b.project_id AND r.root_id=b.root_id AND r.revision_no=b.root_revision
 JOIN resource_lease l ON l.owner_id=a.owner_id AND l.lease_id=a.lease_id
 JOIN node_memory_domain d ON d.owner_id=l.owner_id AND d.node_id=l.node_id AND d.epoch=l.epoch AND d.revision_no=l.inventory_no AND d.domain_id=l.domain_id
 JOIN node_inventory_revision i ON i.owner_id=l.owner_id AND i.node_id=l.node_id AND i.epoch=l.epoch AND i.revision_no=l.inventory_no
 WHERE a.owner_id=NEW.owner_id AND a.job_id=NEW.job_id AND a.reserved_ms=NEW.recorded_ms
 AND b.root_id=NEW.root_id AND b.root_revision=NEW.root_revision AND r.retired=0 AND r.revision_no=(SELECT max(x.revision_no) FROM project_root_revision x WHERE x.owner_id=r.owner_id AND x.project_id=r.project_id AND x.root_id=r.root_id)
 AND b.file_count<=NEW.max_files AND b.total_bytes<=NEW.max_total_bytes
 AND NOT EXISTS(SELECT 1 FROM workspace_manifest_file f WHERE f.owner_id=b.owner_id AND f.workspace_id=b.workspace_id AND f.revision_id=b.revision_id AND f.bytes>NEW.max_file_bytes)
 AND d.observation='measured' AND i.observed_ms<=NEW.recorded_ms AND NEW.recorded_ms-i.observed_ms<=NEW.max_inventory_age_ms)
BEGIN SELECT RAISE(ABORT,'managed test inputs unavailable'); END;
CREATE TRIGGER test_managed_attempt_no_update BEFORE UPDATE ON test_managed_attempt BEGIN SELECT RAISE(ABORT,'test receipt immutable'); END;
CREATE TRIGGER test_managed_attempt_no_delete BEFORE DELETE ON test_managed_attempt BEGIN SELECT RAISE(ABORT,'test receipt retained'); END;
CREATE TRIGGER test_managed_event_guard BEFORE INSERT ON test_job_event
WHEN NEW.state IN ('reserved','running','completed') AND EXISTS(SELECT 1 FROM test_job j JOIN workspace_manifest_binding b ON b.owner_id=j.owner_id AND b.workspace_id=j.workspace_id AND b.revision_id=j.revision_id WHERE j.owner_id=NEW.owner_id AND j.job_id=NEW.job_id)
 AND NOT EXISTS(SELECT 1 FROM test_managed_attempt a WHERE a.owner_id=NEW.owner_id AND a.job_id=NEW.job_id AND a.recorded_ms<=NEW.recorded_ms)
BEGIN SELECT RAISE(ABORT,'managed test receipt required'); END;
CREATE TABLE test_managed_stop (
 owner_id TEXT NOT NULL, job_id TEXT NOT NULL,
 outcome TEXT NOT NULL CHECK(outcome IN ('completed','failed','cancelled')),
 resource_evidence BLOB NOT NULL CHECK(length(resource_evidence)=32),
 snapshot_evidence BLOB NOT NULL CHECK(length(snapshot_evidence)=32),
 outcome_evidence BLOB NOT NULL CHECK(length(outcome_evidence)=32),
 recorded_ms INTEGER NOT NULL CHECK(recorded_ms>=0),
 PRIMARY KEY(owner_id,job_id),
 FOREIGN KEY(owner_id,job_id) REFERENCES test_managed_attempt(owner_id,job_id)
) STRICT;
CREATE TRIGGER test_managed_stop_birth BEFORE INSERT ON test_managed_stop
WHEN NOT EXISTS(SELECT 1 FROM test_job_attempt a JOIN test_managed_attempt m USING(owner_id,job_id)
 JOIN test_job_status s USING(owner_id,job_id) JOIN resource_lease l ON l.owner_id=a.owner_id AND l.lease_id=a.lease_id
 JOIN workspace_snapshot_lease w ON w.owner_id=a.owner_id AND w.snapshot_id=a.snapshot_id
 WHERE a.owner_id=NEW.owner_id AND a.job_id=NEW.job_id AND l.released_ms IS NULL AND w.released_ms IS NULL
 AND s.state IN ('reserved','running','cancel_requested','unknown')
 AND (NEW.outcome<>'completed' OR s.state='running')
 AND (NEW.outcome<>'cancelled' OR s.state<>'running')
 AND NEW.recorded_ms>(SELECT max(e.recorded_ms) FROM test_job_event e WHERE e.owner_id=a.owner_id AND e.job_id=a.job_id))
BEGIN SELECT RAISE(ABORT,'managed test stop unavailable'); END;
CREATE TRIGGER test_managed_stop_no_update BEFORE UPDATE ON test_managed_stop BEGIN SELECT RAISE(ABORT,'test stop immutable'); END;
CREATE TRIGGER test_managed_stop_no_delete BEFORE DELETE ON test_managed_stop BEGIN SELECT RAISE(ABORT,'test stop retained'); END;
CREATE TRIGGER test_managed_resource_release_guard BEFORE UPDATE OF released_ms ON resource_lease
WHEN NEW.released_ms IS NOT NULL AND EXISTS(SELECT 1 FROM test_job_attempt a JOIN test_managed_attempt m USING(owner_id,job_id) WHERE a.owner_id=OLD.owner_id AND a.lease_id=OLD.lease_id)
 AND NOT EXISTS(SELECT 1 FROM test_job_attempt a JOIN test_managed_stop s USING(owner_id,job_id) WHERE a.owner_id=OLD.owner_id AND a.lease_id=OLD.lease_id AND s.recorded_ms=NEW.released_ms AND s.resource_evidence=NEW.release_evidence)
BEGIN SELECT RAISE(ABORT,'managed resource stop required'); END;
CREATE TRIGGER test_managed_snapshot_release_guard BEFORE UPDATE OF released_ms ON workspace_snapshot_lease
WHEN NEW.released_ms IS NOT NULL AND EXISTS(SELECT 1 FROM test_job_attempt a JOIN test_managed_attempt m USING(owner_id,job_id) WHERE a.owner_id=OLD.owner_id AND a.snapshot_id=OLD.snapshot_id)
 AND NOT EXISTS(SELECT 1 FROM test_job_attempt a JOIN test_managed_stop s USING(owner_id,job_id) WHERE a.owner_id=OLD.owner_id AND a.snapshot_id=OLD.snapshot_id AND s.recorded_ms=NEW.released_ms AND s.snapshot_evidence=NEW.release_evidence)
BEGIN SELECT RAISE(ABORT,'managed snapshot stop required'); END;
CREATE TRIGGER test_managed_terminal_guard BEFORE INSERT ON test_job_event
WHEN NEW.state IN ('completed','failed','cancelled') AND EXISTS(SELECT 1 FROM test_managed_attempt a WHERE a.owner_id=NEW.owner_id AND a.job_id=NEW.job_id)
 AND NOT EXISTS(SELECT 1 FROM test_managed_stop s WHERE s.owner_id=NEW.owner_id AND s.job_id=NEW.job_id AND s.outcome=NEW.state AND s.recorded_ms=NEW.recorded_ms AND s.outcome_evidence=NEW.evidence_hash)
BEGIN SELECT RAISE(ABORT,'managed terminal stop required'); END;
