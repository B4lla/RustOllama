-- F19b/e: reviewed test profiles and durable execution receipts, not an
-- executable command registry or authority to run tests or fetch dependencies.
CREATE TABLE test_profile_revision (
 owner_id TEXT NOT NULL, project_id TEXT NOT NULL, profile_id TEXT NOT NULL CHECK(length(profile_id) BETWEEN 1 AND 128 AND profile_id NOT GLOB '*[^a-zA-Z0-9_-]*'), revision_no INTEGER NOT NULL CHECK(revision_no>0),
 scope_kind INTEGER NOT NULL DEFAULT 2 CHECK(scope_kind=2), namespace TEXT NOT NULL DEFAULT 'artifact' CHECK(namespace='artifact'),
 profile_ref TEXT NOT NULL, profile_hash BLOB NOT NULL CHECK(length(profile_hash)=32), policy_hash BLOB NOT NULL CHECK(length(policy_hash)=32), review_ref TEXT NOT NULL CHECK(length(review_ref) BETWEEN 1 AND 128 AND review_ref NOT GLOB '*[^a-zA-Z0-9_-]*'),
 os TEXT NOT NULL CHECK(os IN ('windows','linux','macos')), arch TEXT NOT NULL CHECK(arch IN ('x86_64','aarch64')),
 timeout_ms INTEGER NOT NULL CHECK(timeout_ms>0), recorded_ms INTEGER NOT NULL CHECK(recorded_ms>=0),
 PRIMARY KEY(owner_id,project_id,profile_id,revision_no),
 FOREIGN KEY(owner_id,project_id) REFERENCES owner_project(owner_id,project_id),
 FOREIGN KEY(owner_id,scope_kind,project_id,namespace,profile_ref,profile_hash) REFERENCES cas_ref(owner_id,scope_kind,scope_id,namespace,object_id,blob_hash)
) STRICT;
CREATE TABLE test_job (
 owner_id TEXT NOT NULL, job_id TEXT NOT NULL CHECK(length(job_id) BETWEEN 1 AND 128 AND job_id NOT GLOB '*[^a-zA-Z0-9_-]*'), project_id TEXT NOT NULL, profile_id TEXT NOT NULL, profile_revision INTEGER NOT NULL,
 workspace_id TEXT NOT NULL, revision_id TEXT NOT NULL, idempotency_key TEXT NOT NULL CHECK(length(idempotency_key) BETWEEN 1 AND 128 AND idempotency_key NOT GLOB '*[^a-zA-Z0-9_-]*'), created_ms INTEGER NOT NULL CHECK(created_ms>=0), deadline_ms INTEGER NOT NULL CHECK(deadline_ms>created_ms),
 PRIMARY KEY(owner_id,job_id), UNIQUE(owner_id,idempotency_key),
 FOREIGN KEY(owner_id,project_id,profile_id,profile_revision) REFERENCES test_profile_revision(owner_id,project_id,profile_id,revision_no),
 FOREIGN KEY(owner_id,workspace_id,revision_id) REFERENCES workspace_revision(owner_id,workspace_id,revision_id)
) STRICT;
CREATE TABLE test_job_attempt (
 owner_id TEXT NOT NULL, job_id TEXT NOT NULL, attempt_id TEXT NOT NULL CHECK(length(attempt_id) BETWEEN 1 AND 128 AND attempt_id NOT GLOB '*[^a-zA-Z0-9_-]*'), lease_id TEXT NOT NULL, snapshot_id TEXT NOT NULL,
 environment_hash BLOB NOT NULL CHECK(length(environment_hash)=32), os TEXT NOT NULL CHECK(os IN ('windows','linux','macos')), arch TEXT NOT NULL CHECK(arch IN ('x86_64','aarch64')),
 reserved_ms INTEGER NOT NULL CHECK(reserved_ms>=0),
 PRIMARY KEY(owner_id,job_id), UNIQUE(owner_id,attempt_id), UNIQUE(owner_id,lease_id), UNIQUE(owner_id,snapshot_id),
 FOREIGN KEY(owner_id,job_id) REFERENCES test_job(owner_id,job_id),
 FOREIGN KEY(owner_id,lease_id) REFERENCES resource_lease(owner_id,lease_id),
 FOREIGN KEY(owner_id,snapshot_id) REFERENCES workspace_snapshot_lease(owner_id,snapshot_id)
) STRICT;
CREATE TABLE test_job_event (
 owner_id TEXT NOT NULL, job_id TEXT NOT NULL, seq INTEGER NOT NULL CHECK(seq>0),
 state TEXT NOT NULL CHECK(state IN ('reserved','running','cancel_requested','unknown','completed','failed','cancelled')),
 recorded_ms INTEGER NOT NULL CHECK(recorded_ms>=0), evidence_hash BLOB CHECK(length(evidence_hash)=32),
 PRIMARY KEY(owner_id,job_id,seq),
 FOREIGN KEY(owner_id,job_id) REFERENCES test_job(owner_id,job_id)
) STRICT;
CREATE TABLE test_job_result (
 owner_id TEXT NOT NULL, job_id TEXT NOT NULL, project_id TEXT NOT NULL,
 scope_kind INTEGER NOT NULL DEFAULT 2 CHECK(scope_kind=2), namespace TEXT NOT NULL DEFAULT 'artifact' CHECK(namespace='artifact'),
 result_ref TEXT NOT NULL, result_hash BLOB NOT NULL CHECK(length(result_hash)=32), exit_code INTEGER CHECK(exit_code BETWEEN -2147483648 AND 2147483647),
 duration_ms INTEGER CHECK(duration_ms>=0), recorded_ms INTEGER NOT NULL CHECK(recorded_ms>=0),
 PRIMARY KEY(owner_id,job_id),
 FOREIGN KEY(owner_id,job_id) REFERENCES test_job_attempt(owner_id,job_id),
 FOREIGN KEY(owner_id,scope_kind,project_id,namespace,result_ref,result_hash) REFERENCES cas_ref(owner_id,scope_kind,scope_id,namespace,object_id,blob_hash)
) STRICT;
CREATE VIEW test_job_status AS
 SELECT j.owner_id,j.job_id,coalesce((SELECT e.state FROM test_job_event e WHERE e.owner_id=j.owner_id AND e.job_id=j.job_id ORDER BY e.seq DESC LIMIT 1),'queued') AS state
 FROM test_job j;
CREATE TRIGGER test_profile_birth BEFORE INSERT ON test_profile_revision
WHEN NEW.revision_no<>coalesce((SELECT max(revision_no) FROM test_profile_revision WHERE owner_id=NEW.owner_id AND project_id=NEW.project_id AND profile_id=NEW.profile_id),0)+1
 OR NOT EXISTS(SELECT 1 FROM owner_preference_scope s JOIN local_owner l USING(owner_id) JOIN cas_ref c ON c.owner_id=s.owner_id AND c.scope_kind=s.kind AND c.scope_id=s.id
 WHERE s.owner_id=NEW.owner_id AND s.kind=2 AND s.id=NEW.project_id AND s.live=1 AND c.namespace='artifact' AND c.object_id=NEW.profile_ref AND c.blob_hash=NEW.profile_hash AND c.created_ms<=NEW.recorded_ms)
 OR EXISTS(SELECT 1 FROM test_profile_revision p WHERE p.owner_id=NEW.owner_id AND p.project_id=NEW.project_id AND p.profile_id=NEW.profile_id AND p.revision_no=NEW.revision_no-1 AND p.recorded_ms>NEW.recorded_ms)
BEGIN SELECT RAISE(ABORT,'test profile unavailable'); END;
CREATE TRIGGER test_job_birth BEFORE INSERT ON test_job
WHEN EXISTS(SELECT 1 FROM test_job WHERE owner_id=NEW.owner_id AND idempotency_key=NEW.idempotency_key)
 OR NOT EXISTS(SELECT 1 FROM test_profile_revision p JOIN owner_project x USING(owner_id,project_id) JOIN owner_preference_scope s ON s.owner_id=x.owner_id AND s.kind=2 AND s.id=x.project_id JOIN workspace_revision w ON w.owner_id=x.owner_id AND w.workspace_id=x.workspace_id
 WHERE p.owner_id=NEW.owner_id AND p.project_id=NEW.project_id AND p.profile_id=NEW.profile_id AND p.revision_no=NEW.profile_revision AND x.workspace_id=NEW.workspace_id AND w.revision_id=NEW.revision_id AND s.live=1 AND p.recorded_ms<=NEW.created_ms AND w.created_ms<=NEW.created_ms AND NEW.deadline_ms-NEW.created_ms<=p.timeout_ms
 AND p.revision_no=(SELECT max(y.revision_no) FROM test_profile_revision y WHERE y.owner_id=p.owner_id AND y.project_id=p.project_id AND y.profile_id=p.profile_id))
BEGIN SELECT RAISE(ABORT,'test job unavailable'); END;
CREATE TRIGGER test_attempt_birth BEFORE INSERT ON test_job_attempt
WHEN EXISTS(SELECT 1 FROM test_job_attempt WHERE owner_id=NEW.owner_id AND (attempt_id=NEW.attempt_id OR lease_id=NEW.lease_id OR snapshot_id=NEW.snapshot_id))
 OR EXISTS(SELECT 1 FROM test_job_event WHERE owner_id=NEW.owner_id AND job_id=NEW.job_id)
 OR NOT EXISTS(SELECT 1 FROM test_job j JOIN test_profile_revision p ON p.owner_id=j.owner_id AND p.project_id=j.project_id AND p.profile_id=j.profile_id AND p.revision_no=j.profile_revision
 JOIN resource_lease l ON l.owner_id=j.owner_id AND l.lease_id=NEW.lease_id
 JOIN workspace_snapshot_lease s ON s.owner_id=j.owner_id AND s.snapshot_id=NEW.snapshot_id
 JOIN workspace_transfer_receipt t ON t.owner_id=s.owner_id AND t.snapshot_id=s.snapshot_id
 JOIN node_identity_epoch n ON n.owner_id=l.owner_id AND n.node_id=l.node_id AND n.epoch=l.epoch
 JOIN owner_preference_scope z ON z.owner_id=j.owner_id AND z.kind=2 AND z.id=j.project_id
 WHERE j.owner_id=NEW.owner_id AND j.job_id=NEW.job_id AND z.live=1 AND p.os=NEW.os AND p.arch=NEW.arch AND n.revoked_ms IS NULL AND l.kind='test' AND l.work_ref=NEW.attempt_id AND s.work_ref=NEW.attempt_id
 AND l.node_id=s.node_id AND l.epoch=s.epoch AND s.workspace_id=j.workspace_id AND s.revision_id=j.revision_id AND t.status='verified'
 AND l.released_ms IS NULL AND s.released_ms IS NULL AND j.created_ms<=NEW.reserved_ms AND l.acquired_ms<=NEW.reserved_ms AND t.recorded_ms<=NEW.reserved_ms
 AND NEW.reserved_ms<l.expires_ms AND NEW.reserved_ms<s.expires_ms AND l.expires_ms<=j.deadline_ms AND s.expires_ms<=j.deadline_ms)
BEGIN SELECT RAISE(ABORT,'test attempt unavailable'); END;
CREATE TRIGGER test_result_birth BEFORE INSERT ON test_job_result
WHEN NOT EXISTS(SELECT 1 FROM test_job_attempt a JOIN test_job j USING(owner_id,job_id) JOIN test_job_status z USING(owner_id,job_id)
 JOIN resource_lease l ON l.owner_id=a.owner_id AND l.lease_id=a.lease_id JOIN workspace_snapshot_lease s ON s.owner_id=a.owner_id AND s.snapshot_id=a.snapshot_id
 JOIN cas_ref c ON c.owner_id=j.owner_id AND c.scope_kind=2 AND c.scope_id=j.project_id AND c.namespace='artifact' AND c.object_id=NEW.result_ref AND c.blob_hash=NEW.result_hash
 WHERE a.owner_id=NEW.owner_id AND a.job_id=NEW.job_id AND j.project_id=NEW.project_id AND z.state IN ('running','unknown','cancel_requested')
 AND l.released_ms<=NEW.recorded_ms AND s.released_ms<=NEW.recorded_ms AND c.created_ms<=NEW.recorded_ms)
BEGIN SELECT RAISE(ABORT,'test result unavailable'); END;
CREATE TRIGGER test_event_birth BEFORE INSERT ON test_job_event
WHEN NEW.seq<>coalesce((SELECT max(seq) FROM test_job_event WHERE owner_id=NEW.owner_id AND job_id=NEW.job_id),0)+1
 OR NOT EXISTS(SELECT 1 FROM test_job j WHERE j.owner_id=NEW.owner_id AND j.job_id=NEW.job_id AND j.created_ms<=NEW.recorded_ms)
 OR (NEW.seq=1 AND NEW.state NOT IN ('reserved','cancelled'))
 OR (NEW.seq>1 AND NOT EXISTS(SELECT 1 FROM test_job_event p WHERE p.owner_id=NEW.owner_id AND p.job_id=NEW.job_id AND p.seq=NEW.seq-1 AND p.recorded_ms<=NEW.recorded_ms AND ((p.state='reserved' AND NEW.state IN ('running','cancel_requested','unknown','failed','cancelled')) OR (p.state='running' AND NEW.state IN ('cancel_requested','unknown','completed','failed','cancelled')) OR (p.state='cancel_requested' AND NEW.state IN ('unknown','failed','cancelled')) OR (p.state='unknown' AND NEW.state IN ('failed','cancelled')))))
 OR (NEW.state IN ('reserved','running') AND NOT EXISTS(SELECT 1 FROM test_job_attempt a JOIN resource_lease l ON l.owner_id=a.owner_id AND l.lease_id=a.lease_id JOIN workspace_snapshot_lease s ON s.owner_id=a.owner_id AND s.snapshot_id=a.snapshot_id
 JOIN node_identity_epoch n ON n.owner_id=l.owner_id AND n.node_id=l.node_id AND n.epoch=l.epoch JOIN test_job j ON j.owner_id=a.owner_id AND j.job_id=a.job_id JOIN owner_preference_scope z ON z.owner_id=j.owner_id AND z.kind=2 AND z.id=j.project_id
 WHERE a.owner_id=NEW.owner_id AND a.job_id=NEW.job_id AND z.live=1 AND n.revoked_ms IS NULL AND a.reserved_ms<=NEW.recorded_ms AND l.released_ms IS NULL AND s.released_ms IS NULL AND NEW.recorded_ms<l.expires_ms AND NEW.recorded_ms<s.expires_ms))
 OR (NEW.state IN ('completed','failed','cancelled') AND EXISTS(SELECT 1 FROM test_job_attempt a JOIN resource_lease l ON l.owner_id=a.owner_id AND l.lease_id=a.lease_id JOIN workspace_snapshot_lease s ON s.owner_id=a.owner_id AND s.snapshot_id=a.snapshot_id WHERE a.owner_id=NEW.owner_id AND a.job_id=NEW.job_id AND (l.released_ms IS NULL OR s.released_ms IS NULL OR l.released_ms>NEW.recorded_ms OR s.released_ms>NEW.recorded_ms)))
 OR (NEW.state='completed' AND NOT EXISTS(SELECT 1 FROM test_job_result r WHERE r.owner_id=NEW.owner_id AND r.job_id=NEW.job_id AND r.exit_code=0 AND r.recorded_ms<=NEW.recorded_ms))
 OR (NEW.state IN ('completed','failed') AND NEW.evidence_hash IS NULL)
BEGIN SELECT RAISE(ABORT,'test event unavailable'); END;
CREATE TRIGGER test_profile_revision_duplicate BEFORE INSERT ON test_profile_revision WHEN EXISTS(SELECT 1 FROM test_profile_revision t WHERE t.owner_id=NEW.owner_id AND t.project_id=NEW.project_id AND t.profile_id=NEW.profile_id AND t.revision_no=NEW.revision_no) BEGIN SELECT RAISE(ABORT,'identity retained'); END;
CREATE TRIGGER test_profile_revision_no_update BEFORE UPDATE ON test_profile_revision BEGIN SELECT RAISE(ABORT,'record immutable'); END;
CREATE TRIGGER test_profile_revision_no_delete BEFORE DELETE ON test_profile_revision BEGIN SELECT RAISE(ABORT,'record retained'); END;
CREATE TRIGGER test_job_duplicate BEFORE INSERT ON test_job WHEN EXISTS(SELECT 1 FROM test_job t WHERE t.owner_id=NEW.owner_id AND t.job_id=NEW.job_id) BEGIN SELECT RAISE(ABORT,'identity retained'); END;
CREATE TRIGGER test_job_no_update BEFORE UPDATE ON test_job BEGIN SELECT RAISE(ABORT,'record immutable'); END;
CREATE TRIGGER test_job_no_delete BEFORE DELETE ON test_job BEGIN SELECT RAISE(ABORT,'record retained'); END;
CREATE TRIGGER test_job_attempt_duplicate BEFORE INSERT ON test_job_attempt WHEN EXISTS(SELECT 1 FROM test_job_attempt t WHERE t.owner_id=NEW.owner_id AND t.job_id=NEW.job_id) BEGIN SELECT RAISE(ABORT,'identity retained'); END;
CREATE TRIGGER test_job_attempt_no_update BEFORE UPDATE ON test_job_attempt BEGIN SELECT RAISE(ABORT,'record immutable'); END;
CREATE TRIGGER test_job_attempt_no_delete BEFORE DELETE ON test_job_attempt BEGIN SELECT RAISE(ABORT,'record retained'); END;
CREATE TRIGGER test_job_event_duplicate BEFORE INSERT ON test_job_event WHEN EXISTS(SELECT 1 FROM test_job_event t WHERE t.owner_id=NEW.owner_id AND t.job_id=NEW.job_id AND t.seq=NEW.seq) BEGIN SELECT RAISE(ABORT,'identity retained'); END;
CREATE TRIGGER test_job_event_no_update BEFORE UPDATE ON test_job_event BEGIN SELECT RAISE(ABORT,'record immutable'); END;
CREATE TRIGGER test_job_event_no_delete BEFORE DELETE ON test_job_event BEGIN SELECT RAISE(ABORT,'record retained'); END;
CREATE TRIGGER test_job_result_duplicate BEFORE INSERT ON test_job_result WHEN EXISTS(SELECT 1 FROM test_job_result t WHERE t.owner_id=NEW.owner_id AND t.job_id=NEW.job_id) BEGIN SELECT RAISE(ABORT,'identity retained'); END;
CREATE TRIGGER test_job_result_no_update BEFORE UPDATE ON test_job_result BEGIN SELECT RAISE(ABORT,'record immutable'); END;
CREATE TRIGGER test_job_result_no_delete BEFORE DELETE ON test_job_result BEGIN SELECT RAISE(ABORT,'record retained'); END;
CREATE TRIGGER resource_lease_release_event_time BEFORE UPDATE OF released_ms ON resource_lease
WHEN NEW.released_ms IS NOT NULL AND (EXISTS(SELECT 1 FROM delegated_attempt a JOIN delegated_event e USING(owner_id,run_id,task_id) WHERE a.owner_id=OLD.owner_id AND a.lease_id=OLD.lease_id AND e.state IN ('reserved','running') AND e.recorded_ms>=NEW.released_ms)
 OR EXISTS(SELECT 1 FROM test_job_attempt a JOIN test_job_event e USING(owner_id,job_id) WHERE a.owner_id=OLD.owner_id AND a.lease_id=OLD.lease_id AND e.state IN ('reserved','running') AND e.recorded_ms>=NEW.released_ms))
BEGIN SELECT RAISE(ABORT,'release predates execution intent'); END;
CREATE TRIGGER snapshot_lease_release_event_time BEFORE UPDATE OF released_ms ON workspace_snapshot_lease
WHEN NEW.released_ms IS NOT NULL AND EXISTS(SELECT 1 FROM test_job_attempt a JOIN test_job_event e USING(owner_id,job_id) WHERE a.owner_id=OLD.owner_id AND a.snapshot_id=OLD.snapshot_id AND e.state IN ('reserved','running') AND e.recorded_ms>=NEW.released_ms)
BEGIN SELECT RAISE(ABORT,'snapshot release predates execution intent'); END;
