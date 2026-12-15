-- F16/D126-D129. Durable intent and fencing metadata only. No job dispatch,
-- scheduler service, grant resolution, prompt decryption or recurrence engine.
CREATE TABLE scheduled_job (
 owner_id TEXT NOT NULL, job_id TEXT NOT NULL CHECK(length(job_id) BETWEEN 1 AND 128 AND job_id NOT GLOB '*[^a-zA-Z0-9_-]*'),
 scope_kind INTEGER NOT NULL CHECK(scope_kind BETWEEN 0 AND 3), scope_id TEXT NOT NULL,
 created_ms INTEGER NOT NULL CHECK(created_ms>=0), paused INTEGER NOT NULL DEFAULT 1 CHECK(paused IN (0,1)),
 deleted_ms INTEGER CHECK(deleted_ms>=created_ms),
 PRIMARY KEY(owner_id,job_id), UNIQUE(owner_id,job_id,scope_kind,scope_id),
 CHECK(deleted_ms IS NULL OR paused=1)
) STRICT;
CREATE TABLE scheduled_job_revision (
 owner_id TEXT NOT NULL, job_id TEXT NOT NULL, revision_no INTEGER NOT NULL CHECK(revision_no>0),
 scope_kind INTEGER NOT NULL, scope_id TEXT NOT NULL, created_ms INTEGER NOT NULL CHECK(created_ms>=0),
 schedule_kind TEXT NOT NULL CHECK(schedule_kind IN ('once','recurring')),
 tzid TEXT NOT NULL CHECK(length(tzid) BETWEEN 1 AND 128),
 rrule TEXT CHECK(length(CAST(rrule AS BLOB)) BETWEEN 1 AND 4096),
 missed TEXT NOT NULL CHECK(missed IN ('skip','run_once')),
 policy_hash BLOB NOT NULL CHECK(length(policy_hash)=32),
 prompt_namespace TEXT NOT NULL DEFAULT 'artifact' CHECK(prompt_namespace='artifact'),
 prompt_ref TEXT NOT NULL, prompt_hash BLOB NOT NULL CHECK(length(prompt_hash)=32),
 snapshot_namespace TEXT NOT NULL DEFAULT 'revision' CHECK(snapshot_namespace='revision'),
 snapshot_ref TEXT, snapshot_hash BLOB CHECK(length(snapshot_hash)=32),
 target_kind TEXT NOT NULL CHECK(target_kind IN ('local','provider')),
 model_ref TEXT NOT NULL CHECK(length(model_ref) BETWEEN 1 AND 256),
 account_ref TEXT CHECK(length(account_ref) BETWEEN 1 AND 128 AND account_ref NOT GLOB '*[^a-zA-Z0-9_-]*'),
 time_budget_ms INTEGER NOT NULL CHECK(time_budget_ms>0), token_budget INTEGER NOT NULL CHECK(token_budget>0),
 max_attempts INTEGER NOT NULL CHECK(max_attempts BETWEEN 1 AND 3),
 PRIMARY KEY(owner_id,job_id,revision_no),
 FOREIGN KEY(owner_id,job_id,scope_kind,scope_id) REFERENCES scheduled_job(owner_id,job_id,scope_kind,scope_id),
 FOREIGN KEY(owner_id,scope_kind,scope_id,prompt_namespace,prompt_ref,prompt_hash) REFERENCES cas_ref(owner_id,scope_kind,scope_id,namespace,object_id,blob_hash),
 FOREIGN KEY(owner_id,scope_kind,scope_id,snapshot_namespace,snapshot_ref,snapshot_hash) REFERENCES cas_ref(owner_id,scope_kind,scope_id,namespace,object_id,blob_hash),
 CHECK((schedule_kind='once' AND rrule IS NULL) OR (schedule_kind='recurring' AND rrule IS NOT NULL)),
 CHECK((snapshot_ref IS NULL)=(snapshot_hash IS NULL)),
 CHECK((target_kind='local' AND account_ref IS NULL) OR (target_kind='provider' AND account_ref IS NOT NULL))
) STRICT;
CREATE TABLE scheduled_grant_ref (
 owner_id TEXT NOT NULL, job_id TEXT NOT NULL, revision_no INTEGER NOT NULL,
 grant_ref TEXT NOT NULL CHECK(length(grant_ref) BETWEEN 1 AND 128 AND grant_ref NOT GLOB '*[^a-zA-Z0-9_-]*'),
 recorded_ms INTEGER NOT NULL CHECK(recorded_ms>=0), expires_ms INTEGER CHECK(expires_ms>recorded_ms),
 PRIMARY KEY(owner_id,job_id,revision_no,grant_ref),
 FOREIGN KEY(owner_id,job_id,revision_no) REFERENCES scheduled_job_revision(owner_id,job_id,revision_no)
) STRICT;
CREATE TABLE scheduled_occurrence (
 owner_id TEXT NOT NULL, job_id TEXT NOT NULL, due_ms INTEGER NOT NULL CHECK(due_ms>=0),
 revision_no INTEGER NOT NULL, idempotency_key TEXT NOT NULL CHECK(length(idempotency_key) BETWEEN 1 AND 128 AND idempotency_key NOT GLOB '*[^a-zA-Z0-9_-]*'),
 created_ms INTEGER NOT NULL CHECK(created_ms>=0),
 latest_start_ms INTEGER NOT NULL CHECK(latest_start_ms>=due_ms),
 expires_ms INTEGER NOT NULL CHECK(expires_ms>latest_start_ms),
 closed_ms INTEGER CHECK(closed_ms>=created_ms), close_reason TEXT CHECK(close_reason IN ('skipped','cancelled','expired')),
 PRIMARY KEY(owner_id,job_id,due_ms), UNIQUE(owner_id,idempotency_key),
 FOREIGN KEY(owner_id,job_id,revision_no) REFERENCES scheduled_job_revision(owner_id,job_id,revision_no),
 CHECK((closed_ms IS NULL)=(close_reason IS NULL))
) STRICT;
CREATE INDEX scheduled_due ON scheduled_occurrence(due_ms) WHERE closed_ms IS NULL;
CREATE TABLE scheduled_attempt (
 owner_id TEXT NOT NULL, job_id TEXT NOT NULL, due_ms INTEGER NOT NULL,
 attempt_no INTEGER NOT NULL CHECK(attempt_no BETWEEN 1 AND 3),
 attempt_id TEXT NOT NULL CHECK(length(attempt_id) BETWEEN 1 AND 128 AND attempt_id NOT GLOB '*[^a-zA-Z0-9_-]*'),
 worker_id TEXT NOT NULL CHECK(length(worker_id) BETWEEN 1 AND 128 AND worker_id NOT GLOB '*[^a-zA-Z0-9_-]*'),
 state TEXT NOT NULL CHECK(state IN ('reserved','running','cancel_requested','unknown','released_before_dispatch','succeeded','failed','cancelled')),
 created_ms INTEGER NOT NULL CHECK(created_ms>=0), updated_ms INTEGER NOT NULL CHECK(updated_ms>=created_ms),
 lease_until_ms INTEGER NOT NULL CHECK(lease_until_ms>created_ms),
 released_ms INTEGER CHECK(released_ms=updated_ms),
 PRIMARY KEY(owner_id,job_id,due_ms,attempt_no), UNIQUE(owner_id,attempt_id),
 FOREIGN KEY(owner_id,job_id,due_ms) REFERENCES scheduled_occurrence(owner_id,job_id,due_ms),
 CHECK((released_ms IS NULL)=(state IN ('reserved','running','cancel_requested','unknown')))
) STRICT;
CREATE UNIQUE INDEX scheduled_active_job ON scheduled_attempt(owner_id,job_id) WHERE released_ms IS NULL;
CREATE UNIQUE INDEX scheduled_active_worker ON scheduled_attempt(worker_id) WHERE released_ms IS NULL;
CREATE VIEW scheduled_occurrence_status AS
 SELECT o.owner_id,o.job_id,o.due_ms,o.revision_no,
 coalesce(o.close_reason,(SELECT CASE a.state WHEN 'released_before_dispatch' THEN 'pending' ELSE a.state END
 FROM scheduled_attempt a WHERE a.owner_id=o.owner_id AND a.job_id=o.job_id AND a.due_ms=o.due_ms ORDER BY a.attempt_no DESC LIMIT 1),'pending') AS state
 FROM scheduled_occurrence o;
CREATE TRIGGER scheduled_job_birth BEFORE INSERT ON scheduled_job
WHEN NEW.paused<>1 OR NEW.deleted_ms IS NOT NULL OR EXISTS(SELECT 1 FROM scheduled_job WHERE owner_id=NEW.owner_id AND job_id=NEW.job_id)
 OR NOT EXISTS(SELECT 1 FROM owner_preference_scope s JOIN local_owner l USING(owner_id)
 WHERE s.owner_id=NEW.owner_id AND s.kind=NEW.scope_kind AND s.id=NEW.scope_id AND s.live=1)
BEGIN SELECT RAISE(ABORT,'scheduled job unavailable'); END;
CREATE TRIGGER scheduled_job_transition BEFORE UPDATE ON scheduled_job
WHEN OLD.deleted_ms IS NOT NULL OR NEW.owner_id<>OLD.owner_id OR NEW.job_id<>OLD.job_id OR NEW.scope_kind<>OLD.scope_kind OR NEW.scope_id<>OLD.scope_id OR NEW.created_ms<>OLD.created_ms
 OR (NEW.paused=0 AND NOT EXISTS(SELECT 1 FROM owner_preference_scope s JOIN local_owner l USING(owner_id)
 WHERE s.owner_id=OLD.owner_id AND s.kind=OLD.scope_kind AND s.id=OLD.scope_id AND s.live=1))
 OR (NEW.deleted_ms IS NOT NULL AND EXISTS(SELECT 1 FROM scheduled_occurrence_status o WHERE o.owner_id=OLD.owner_id AND o.job_id=OLD.job_id AND o.state IN ('pending','reserved','running','cancel_requested','unknown')))
 OR (NEW.deleted_ms IS NOT NULL AND (EXISTS(SELECT 1 FROM scheduled_job_revision r WHERE r.owner_id=OLD.owner_id AND r.job_id=OLD.job_id AND r.created_ms>NEW.deleted_ms)
 OR EXISTS(SELECT 1 FROM scheduled_occurrence o WHERE o.owner_id=OLD.owner_id AND o.job_id=OLD.job_id AND (o.created_ms>NEW.deleted_ms OR o.closed_ms>NEW.deleted_ms))
 OR EXISTS(SELECT 1 FROM scheduled_attempt a WHERE a.owner_id=OLD.owner_id AND a.job_id=OLD.job_id AND a.updated_ms>NEW.deleted_ms)))
BEGIN SELECT RAISE(ABORT,'scheduled job transition unavailable'); END;
CREATE TRIGGER scheduled_job_no_delete BEFORE DELETE ON scheduled_job BEGIN SELECT RAISE(ABORT,'scheduled tombstone retained'); END;
CREATE TRIGGER scheduled_revision_birth BEFORE INSERT ON scheduled_job_revision
WHEN NEW.revision_no<>coalesce((SELECT max(revision_no) FROM scheduled_job_revision WHERE owner_id=NEW.owner_id AND job_id=NEW.job_id),0)+1
 OR NOT EXISTS(SELECT 1 FROM scheduled_job j JOIN owner_preference_scope s ON s.owner_id=j.owner_id AND s.kind=j.scope_kind AND s.id=j.scope_id
 WHERE j.owner_id=NEW.owner_id AND j.job_id=NEW.job_id AND j.paused=1 AND j.deleted_ms IS NULL AND s.live=1 AND j.created_ms<=NEW.created_ms)
 OR EXISTS(SELECT 1 FROM scheduled_attempt a WHERE a.owner_id=NEW.owner_id AND a.job_id=NEW.job_id AND a.released_ms IS NULL)
 OR EXISTS(SELECT 1 FROM scheduled_job_revision r WHERE r.owner_id=NEW.owner_id AND r.job_id=NEW.job_id AND r.revision_no=NEW.revision_no-1 AND r.created_ms>NEW.created_ms)
BEGIN SELECT RAISE(ABORT,'scheduled revision unavailable'); END;
CREATE TRIGGER scheduled_revision_no_update BEFORE UPDATE ON scheduled_job_revision BEGIN SELECT RAISE(ABORT,'scheduled revision immutable'); END;
CREATE TRIGGER scheduled_revision_no_delete BEFORE DELETE ON scheduled_job_revision BEGIN SELECT RAISE(ABORT,'scheduled revision retained'); END;
CREATE TRIGGER scheduled_grant_birth BEFORE INSERT ON scheduled_grant_ref
WHEN EXISTS(SELECT 1 FROM scheduled_grant_ref WHERE owner_id=NEW.owner_id AND job_id=NEW.job_id AND revision_no=NEW.revision_no AND grant_ref=NEW.grant_ref)
 OR EXISTS(SELECT 1 FROM scheduled_occurrence WHERE owner_id=NEW.owner_id AND job_id=NEW.job_id AND revision_no=NEW.revision_no)
 OR NOT EXISTS(SELECT 1 FROM scheduled_job_revision r JOIN scheduled_job j USING(owner_id,job_id)
 WHERE r.owner_id=NEW.owner_id AND r.job_id=NEW.job_id AND r.revision_no=NEW.revision_no AND r.created_ms<=NEW.recorded_ms AND j.paused=1 AND j.deleted_ms IS NULL)
BEGIN SELECT RAISE(ABORT,'scheduled grant reference unavailable'); END;
CREATE TRIGGER scheduled_grant_no_update BEFORE UPDATE ON scheduled_grant_ref BEGIN SELECT RAISE(ABORT,'grant reference immutable'); END;
CREATE TRIGGER scheduled_grant_no_delete BEFORE DELETE ON scheduled_grant_ref BEGIN SELECT RAISE(ABORT,'grant reference retained'); END;
CREATE TRIGGER scheduled_occurrence_birth BEFORE INSERT ON scheduled_occurrence
WHEN NEW.closed_ms IS NOT NULL OR EXISTS(SELECT 1 FROM scheduled_occurrence WHERE owner_id=NEW.owner_id AND ((job_id=NEW.job_id AND due_ms=NEW.due_ms) OR idempotency_key=NEW.idempotency_key))
 OR NOT EXISTS(SELECT 1 FROM scheduled_job_revision r JOIN scheduled_job j USING(owner_id,job_id)
 JOIN owner_preference_scope s ON s.owner_id=j.owner_id AND s.kind=j.scope_kind AND s.id=j.scope_id
 WHERE r.owner_id=NEW.owner_id AND r.job_id=NEW.job_id AND r.revision_no=NEW.revision_no AND r.created_ms<=NEW.created_ms
 AND j.deleted_ms IS NULL AND s.live=1 AND r.revision_no=(SELECT max(p.revision_no) FROM scheduled_job_revision p WHERE p.owner_id=r.owner_id AND p.job_id=r.job_id)
 AND (r.schedule_kind='recurring' OR NOT EXISTS(SELECT 1 FROM scheduled_occurrence o WHERE o.owner_id=r.owner_id AND o.job_id=r.job_id AND o.revision_no=r.revision_no)))
BEGIN SELECT RAISE(ABORT,'scheduled occurrence unavailable'); END;
CREATE TRIGGER scheduled_occurrence_close BEFORE UPDATE ON scheduled_occurrence
WHEN OLD.closed_ms IS NOT NULL OR NEW.closed_ms IS NULL OR NEW.owner_id<>OLD.owner_id OR NEW.job_id<>OLD.job_id OR NEW.due_ms<>OLD.due_ms
 OR NEW.revision_no<>OLD.revision_no OR NEW.idempotency_key<>OLD.idempotency_key OR NEW.created_ms<>OLD.created_ms OR NEW.latest_start_ms<>OLD.latest_start_ms OR NEW.expires_ms<>OLD.expires_ms
 OR (NEW.close_reason='expired' AND NEW.closed_ms<OLD.expires_ms)
 OR EXISTS(SELECT 1 FROM scheduled_attempt a WHERE a.owner_id=OLD.owner_id AND a.job_id=OLD.job_id AND a.due_ms=OLD.due_ms AND (a.state<>'released_before_dispatch' OR a.updated_ms>NEW.closed_ms))
BEGIN SELECT RAISE(ABORT,'scheduled occurrence close unavailable'); END;
CREATE TRIGGER scheduled_occurrence_no_delete BEFORE DELETE ON scheduled_occurrence BEGIN SELECT RAISE(ABORT,'occurrence retained'); END;
CREATE TRIGGER scheduled_attempt_birth BEFORE INSERT ON scheduled_attempt
WHEN NEW.state<>'reserved' OR NEW.created_ms<>NEW.updated_ms OR NEW.released_ms IS NOT NULL
 OR EXISTS(SELECT 1 FROM scheduled_attempt WHERE owner_id=NEW.owner_id AND attempt_id=NEW.attempt_id)
 OR EXISTS(SELECT 1 FROM scheduled_attempt WHERE released_ms IS NULL AND (worker_id=NEW.worker_id OR (owner_id=NEW.owner_id AND job_id=NEW.job_id)))
 OR NEW.attempt_no<>coalesce((SELECT max(attempt_no) FROM scheduled_attempt WHERE owner_id=NEW.owner_id AND job_id=NEW.job_id AND due_ms=NEW.due_ms),0)+1
 OR EXISTS(SELECT 1 FROM scheduled_attempt a WHERE a.owner_id=NEW.owner_id AND a.job_id=NEW.job_id AND a.due_ms=NEW.due_ms AND (a.state<>'released_before_dispatch' OR a.updated_ms>NEW.created_ms))
 OR NOT EXISTS(SELECT 1 FROM scheduled_occurrence o JOIN scheduled_job_revision r USING(owner_id,job_id,revision_no)
 JOIN scheduled_job j USING(owner_id,job_id) JOIN owner_preference_scope s ON s.owner_id=j.owner_id AND s.kind=j.scope_kind AND s.id=j.scope_id
 WHERE o.owner_id=NEW.owner_id AND o.job_id=NEW.job_id AND o.due_ms=NEW.due_ms AND o.closed_ms IS NULL AND j.paused=0 AND j.deleted_ms IS NULL AND s.live=1
 AND r.revision_no=(SELECT max(p.revision_no) FROM scheduled_job_revision p WHERE p.owner_id=r.owner_id AND p.job_id=r.job_id)
 AND NOT EXISTS(SELECT 1 FROM scheduled_grant_ref g WHERE g.owner_id=r.owner_id AND g.job_id=r.job_id AND g.revision_no=r.revision_no AND g.expires_ms IS NOT NULL AND g.expires_ms<=NEW.created_ms)
 AND NEW.attempt_no<=r.max_attempts AND NEW.created_ms>=o.created_ms AND NEW.created_ms>=o.due_ms AND NEW.created_ms<=o.latest_start_ms AND NEW.lease_until_ms<=o.expires_ms)
BEGIN SELECT RAISE(ABORT,'scheduled reservation unavailable'); END;
CREATE TRIGGER scheduled_attempt_transition BEFORE UPDATE ON scheduled_attempt
WHEN OLD.released_ms IS NOT NULL OR NEW.owner_id<>OLD.owner_id OR NEW.job_id<>OLD.job_id OR NEW.due_ms<>OLD.due_ms OR NEW.attempt_no<>OLD.attempt_no
 OR NEW.attempt_id<>OLD.attempt_id OR NEW.worker_id<>OLD.worker_id OR NEW.created_ms<>OLD.created_ms OR NEW.updated_ms<OLD.updated_ms
 OR NOT ((OLD.state='reserved' AND NEW.state IN ('reserved','running','cancel_requested','unknown','released_before_dispatch'))
 OR (OLD.state='running' AND NEW.state IN ('running','cancel_requested','unknown','succeeded','failed','cancelled'))
 OR (OLD.state='cancel_requested' AND NEW.state IN ('unknown','succeeded','failed','cancelled'))
 OR (OLD.state='unknown' AND NEW.state IN ('succeeded','failed','cancelled')))
 OR (NEW.lease_until_ms<>OLD.lease_until_ms AND NOT (NEW.state=OLD.state AND OLD.state IN ('reserved','running') AND NEW.lease_until_ms>OLD.lease_until_ms))
 OR (NEW.state IN ('reserved','running') AND NOT EXISTS(SELECT 1 FROM scheduled_occurrence o JOIN scheduled_job j USING(owner_id,job_id)
 JOIN owner_preference_scope s ON s.owner_id=j.owner_id AND s.kind=j.scope_kind AND s.id=j.scope_id
 WHERE o.owner_id=OLD.owner_id AND o.job_id=OLD.job_id AND o.due_ms=OLD.due_ms AND o.closed_ms IS NULL
 AND s.live=1 AND (j.paused=0 OR (OLD.state='running' AND NEW.state='running')) AND j.deleted_ms IS NULL AND NEW.updated_ms<OLD.lease_until_ms AND NEW.updated_ms<NEW.lease_until_ms AND NEW.lease_until_ms<=o.expires_ms
 AND NOT EXISTS(SELECT 1 FROM scheduled_grant_ref g WHERE g.owner_id=o.owner_id AND g.job_id=o.job_id AND g.revision_no=o.revision_no AND g.expires_ms IS NOT NULL AND g.expires_ms<=NEW.updated_ms)
 AND (OLD.state<>'reserved' OR NEW.state<>'running' OR NEW.updated_ms<=o.latest_start_ms)))
BEGIN SELECT RAISE(ABORT,'scheduled attempt transition unavailable'); END;
CREATE TRIGGER scheduled_attempt_no_delete BEFORE DELETE ON scheduled_attempt BEGIN SELECT RAISE(ABORT,'attempt identity retained'); END;
