-- F15/F15d: durable DAG declarations and review receipts. No dispatch,
-- effective grants, authenticated consent, semantic retrieval or patch apply.
CREATE TABLE delegation_budget (
 owner_id TEXT NOT NULL, run_id TEXT NOT NULL, session_id TEXT NOT NULL, workspace_id TEXT NOT NULL, revision_id TEXT NOT NULL,
 max_tasks INTEGER NOT NULL CHECK(max_tasks>0), max_parallel INTEGER NOT NULL CHECK(max_parallel BETWEEN 1 AND max_tasks),
 token_budget INTEGER NOT NULL CHECK(token_budget>0), created_ms INTEGER NOT NULL CHECK(created_ms>=0), deadline_ms INTEGER NOT NULL CHECK(deadline_ms>created_ms),
 policy_hash BLOB NOT NULL CHECK(length(policy_hash)=32),
 PRIMARY KEY(owner_id,run_id),
 FOREIGN KEY(owner_id,run_id) REFERENCES run_session(owner_id,run_id),
 FOREIGN KEY(owner_id,session_id) REFERENCES conversation_session(owner_id,session_id),
 FOREIGN KEY(owner_id,workspace_id,revision_id) REFERENCES workspace_revision(owner_id,workspace_id,revision_id)
) STRICT;
CREATE TABLE delegated_task (
 owner_id TEXT NOT NULL, run_id TEXT NOT NULL, task_id TEXT NOT NULL CHECK(length(task_id) BETWEEN 1 AND 128 AND task_id NOT GLOB '*[^a-zA-Z0-9_-]*'), ordinal INTEGER NOT NULL CHECK(ordinal>0),
 idempotency_key TEXT NOT NULL CHECK(length(idempotency_key) BETWEEN 1 AND 128 AND idempotency_key NOT GLOB '*[^a-zA-Z0-9_-]*'), agent_ref TEXT NOT NULL CHECK(length(agent_ref) BETWEEN 1 AND 128 AND agent_ref NOT GLOB '*[^a-zA-Z0-9_-]*'), spec_hash BLOB NOT NULL CHECK(length(spec_hash)=32), model_selector_hash BLOB NOT NULL CHECK(length(model_selector_hash)=32), grants_hash BLOB NOT NULL CHECK(length(grants_hash)=32),
 access TEXT NOT NULL CHECK(access IN ('read_only','isolated_write')),
 tokens INTEGER NOT NULL CHECK(tokens>0), created_ms INTEGER NOT NULL CHECK(created_ms>=0), deadline_ms INTEGER NOT NULL CHECK(deadline_ms>created_ms),
 PRIMARY KEY(owner_id,run_id,task_id), UNIQUE(owner_id,run_id,ordinal), UNIQUE(owner_id,idempotency_key),
 FOREIGN KEY(owner_id,run_id) REFERENCES delegation_budget(owner_id,run_id)
) STRICT;
CREATE TABLE delegated_dependency (
 owner_id TEXT NOT NULL, run_id TEXT NOT NULL, task_id TEXT NOT NULL, depends_on TEXT NOT NULL,
 PRIMARY KEY(owner_id,run_id,task_id,depends_on),
 FOREIGN KEY(owner_id,run_id,task_id) REFERENCES delegated_task(owner_id,run_id,task_id),
 FOREIGN KEY(owner_id,run_id,depends_on) REFERENCES delegated_task(owner_id,run_id,task_id),
 CHECK(task_id<>depends_on)
) STRICT;
CREATE TABLE delegated_task_seal (
 owner_id TEXT NOT NULL, run_id TEXT NOT NULL, task_id TEXT NOT NULL, sealed_ms INTEGER NOT NULL CHECK(sealed_ms>=0),
 PRIMARY KEY(owner_id,run_id,task_id),
 FOREIGN KEY(owner_id,run_id,task_id) REFERENCES delegated_task(owner_id,run_id,task_id)
) STRICT;
CREATE TABLE delegated_attempt (
 owner_id TEXT NOT NULL, run_id TEXT NOT NULL, task_id TEXT NOT NULL, attempt_id TEXT NOT NULL CHECK(length(attempt_id) BETWEEN 1 AND 128 AND attempt_id NOT GLOB '*[^a-zA-Z0-9_-]*'), lease_id TEXT NOT NULL,
 reserved_ms INTEGER NOT NULL CHECK(reserved_ms>=0),
 PRIMARY KEY(owner_id,run_id,task_id), UNIQUE(owner_id,attempt_id), UNIQUE(owner_id,lease_id),
 FOREIGN KEY(owner_id,run_id,task_id) REFERENCES delegated_task_seal(owner_id,run_id,task_id),
 FOREIGN KEY(owner_id,lease_id) REFERENCES resource_lease(owner_id,lease_id)
) STRICT;
CREATE TABLE delegated_event (
 owner_id TEXT NOT NULL, run_id TEXT NOT NULL, task_id TEXT NOT NULL, seq INTEGER NOT NULL CHECK(seq>0),
 state TEXT NOT NULL CHECK(state IN ('reserved','running','cancel_requested','unknown','awaiting_review','accepted','rejected','failed','blocked','cancelled')),
 recorded_ms INTEGER NOT NULL CHECK(recorded_ms>=0), evidence_hash BLOB CHECK(length(evidence_hash)=32),
 PRIMARY KEY(owner_id,run_id,task_id,seq),
 FOREIGN KEY(owner_id,run_id,task_id) REFERENCES delegated_task_seal(owner_id,run_id,task_id)
) STRICT;
CREATE TABLE delegated_result (
 owner_id TEXT NOT NULL, run_id TEXT NOT NULL, task_id TEXT NOT NULL, session_id TEXT NOT NULL,
 scope_kind INTEGER NOT NULL DEFAULT 3 CHECK(scope_kind=3), namespace TEXT NOT NULL DEFAULT 'artifact' CHECK(namespace='artifact'),
 result_ref TEXT NOT NULL, result_hash BLOB NOT NULL CHECK(length(result_hash)=32), model_hash BLOB NOT NULL CHECK(length(model_hash)=32), patch_hash BLOB CHECK(length(patch_hash)=32),
 tokens INTEGER NOT NULL CHECK(tokens>=0), recorded_ms INTEGER NOT NULL CHECK(recorded_ms>=0),
 PRIMARY KEY(owner_id,run_id,task_id),
 FOREIGN KEY(owner_id,run_id,task_id) REFERENCES delegated_attempt(owner_id,run_id,task_id),
 FOREIGN KEY(owner_id,scope_kind,session_id,namespace,result_ref,result_hash) REFERENCES cas_ref(owner_id,scope_kind,scope_id,namespace,object_id,blob_hash)
) STRICT;
CREATE VIEW delegated_task_status AS
 SELECT t.owner_id,t.run_id,t.task_id,coalesce((SELECT e.state FROM delegated_event e WHERE e.owner_id=t.owner_id AND e.run_id=t.run_id AND e.task_id=t.task_id ORDER BY e.seq DESC LIMIT 1),'queued') AS state
 FROM delegated_task t;
CREATE TRIGGER delegation_budget_birth BEFORE INSERT ON delegation_budget
WHEN NOT EXISTS(SELECT 1 FROM run_session b JOIN run r USING(owner_id,run_id)
 JOIN owner_preference_scope s ON s.owner_id=b.owner_id AND s.kind=3 AND s.id=b.session_id
 JOIN local_owner l ON l.owner_id=b.owner_id JOIN workspace_revision w ON w.owner_id=b.owner_id AND w.workspace_id=s.workspace_id
 WHERE b.owner_id=NEW.owner_id AND b.run_id=NEW.run_id AND b.session_id=NEW.session_id AND s.live=1 AND w.workspace_id=NEW.workspace_id AND w.revision_id=NEW.revision_id AND w.created_ms<=NEW.created_ms AND r.created_ms<=NEW.created_ms AND r.state NOT IN ('completed','failed','cancelled','interrupted'))
BEGIN SELECT RAISE(ABORT,'delegation scope unavailable'); END;
CREATE TRIGGER delegated_task_birth BEFORE INSERT ON delegated_task
WHEN EXISTS(SELECT 1 FROM delegated_task WHERE owner_id=NEW.owner_id AND (idempotency_key=NEW.idempotency_key OR (run_id=NEW.run_id AND ordinal=NEW.ordinal)))
 OR NOT EXISTS(SELECT 1 FROM delegation_budget b JOIN run r USING(owner_id,run_id) JOIN owner_preference_scope s ON s.owner_id=b.owner_id AND s.kind=3 AND s.id=b.session_id
 WHERE b.owner_id=NEW.owner_id AND b.run_id=NEW.run_id AND s.live=1 AND r.state NOT IN ('completed','failed','cancelled','interrupted')
 AND NEW.ordinal=coalesce((SELECT max(t.ordinal) FROM delegated_task t WHERE t.owner_id=b.owner_id AND t.run_id=b.run_id),0)+1 AND NEW.ordinal<=b.max_tasks
 AND NEW.tokens<=b.token_budget-coalesce((SELECT sum(t.tokens) FROM delegated_task t WHERE t.owner_id=b.owner_id AND t.run_id=b.run_id),0)
 AND b.created_ms<=NEW.created_ms AND NEW.deadline_ms<=b.deadline_ms)
BEGIN SELECT RAISE(ABORT,'task budget unavailable'); END;
CREATE TRIGGER delegated_dependency_birth BEFORE INSERT ON delegated_dependency
WHEN EXISTS(SELECT 1 FROM delegated_task_seal WHERE owner_id=NEW.owner_id AND run_id=NEW.run_id AND task_id=NEW.task_id)
 OR NOT EXISTS(SELECT 1 FROM delegated_task a JOIN delegated_task b USING(owner_id,run_id) WHERE a.owner_id=NEW.owner_id AND a.run_id=NEW.run_id AND a.task_id=NEW.task_id AND b.task_id=NEW.depends_on AND b.ordinal<a.ordinal)
BEGIN SELECT RAISE(ABORT,'DAG edge unavailable'); END;
CREATE TRIGGER delegated_task_seal_birth BEFORE INSERT ON delegated_task_seal
WHEN NOT EXISTS(SELECT 1 FROM delegated_task t WHERE t.owner_id=NEW.owner_id AND t.run_id=NEW.run_id AND t.task_id=NEW.task_id AND t.created_ms<=NEW.sealed_ms AND NEW.sealed_ms<t.deadline_ms)
BEGIN SELECT RAISE(ABORT,'task seal unavailable'); END;
CREATE TRIGGER delegated_attempt_birth BEFORE INSERT ON delegated_attempt
WHEN EXISTS(SELECT 1 FROM delegated_attempt WHERE owner_id=NEW.owner_id AND (attempt_id=NEW.attempt_id OR lease_id=NEW.lease_id))
 OR EXISTS(SELECT 1 FROM delegated_event WHERE owner_id=NEW.owner_id AND run_id=NEW.run_id AND task_id=NEW.task_id)
 OR EXISTS(SELECT 1 FROM delegated_dependency d LEFT JOIN delegated_task_status s ON s.owner_id=d.owner_id AND s.run_id=d.run_id AND s.task_id=d.depends_on WHERE d.owner_id=NEW.owner_id AND d.run_id=NEW.run_id AND d.task_id=NEW.task_id AND s.state IS NOT 'accepted')
 OR NOT EXISTS(SELECT 1 FROM delegated_task t JOIN delegated_task_seal z USING(owner_id,run_id,task_id) JOIN delegation_budget b USING(owner_id,run_id) JOIN run r USING(owner_id,run_id)
 JOIN owner_preference_scope s ON s.owner_id=b.owner_id AND s.kind=3 AND s.id=b.session_id JOIN resource_lease l ON l.owner_id=t.owner_id AND l.lease_id=NEW.lease_id
 JOIN node_identity_epoch n ON n.owner_id=l.owner_id AND n.node_id=l.node_id AND n.epoch=l.epoch
 WHERE t.owner_id=NEW.owner_id AND t.run_id=NEW.run_id AND t.task_id=NEW.task_id AND s.live=1 AND r.state NOT IN ('completed','failed','cancelled','interrupted') AND n.revoked_ms IS NULL AND l.kind='agent' AND l.work_ref=NEW.attempt_id AND l.released_ms IS NULL
 AND l.acquired_ms<=NEW.reserved_ms AND z.sealed_ms<=NEW.reserved_ms AND NEW.reserved_ms<l.expires_ms AND l.expires_ms<=t.deadline_ms
 AND (SELECT count(*) FROM delegated_attempt a JOIN resource_lease k ON k.owner_id=a.owner_id AND k.lease_id=a.lease_id WHERE a.owner_id=b.owner_id AND a.run_id=b.run_id AND k.released_ms IS NULL)<b.max_parallel)
BEGIN SELECT RAISE(ABORT,'delegated attempt unavailable'); END;
CREATE TRIGGER delegated_result_birth BEFORE INSERT ON delegated_result
WHEN NOT EXISTS(SELECT 1 FROM delegated_attempt a JOIN delegated_task t USING(owner_id,run_id,task_id) JOIN delegation_budget b USING(owner_id,run_id)
 JOIN resource_lease l ON l.owner_id=a.owner_id AND l.lease_id=a.lease_id JOIN delegated_task_status s USING(owner_id,run_id,task_id)
 JOIN cas_ref c ON c.owner_id=b.owner_id AND c.scope_kind=3 AND c.scope_id=b.session_id AND c.namespace='artifact' AND c.object_id=NEW.result_ref AND c.blob_hash=NEW.result_hash
 WHERE a.owner_id=NEW.owner_id AND a.run_id=NEW.run_id AND a.task_id=NEW.task_id AND b.session_id=NEW.session_id AND s.state='running' AND l.released_ms<=NEW.recorded_ms AND l.released_ms<=t.deadline_ms AND c.created_ms<=NEW.recorded_ms AND NEW.tokens<=t.tokens AND (t.access='isolated_write' OR NEW.patch_hash IS NULL))
BEGIN SELECT RAISE(ABORT,'delegated result unavailable'); END;
CREATE TRIGGER delegated_event_birth BEFORE INSERT ON delegated_event
WHEN NEW.seq<>coalesce((SELECT max(seq) FROM delegated_event WHERE owner_id=NEW.owner_id AND run_id=NEW.run_id AND task_id=NEW.task_id),0)+1
 OR NOT EXISTS(SELECT 1 FROM delegated_task_seal z WHERE z.owner_id=NEW.owner_id AND z.run_id=NEW.run_id AND z.task_id=NEW.task_id AND z.sealed_ms<=NEW.recorded_ms)
 OR (NEW.seq=1 AND NEW.state NOT IN ('reserved','blocked','cancelled'))
 OR (NEW.seq>1 AND NOT EXISTS(SELECT 1 FROM delegated_event p WHERE p.owner_id=NEW.owner_id AND p.run_id=NEW.run_id AND p.task_id=NEW.task_id AND p.seq=NEW.seq-1 AND p.recorded_ms<=NEW.recorded_ms AND ((p.state='reserved' AND NEW.state IN ('running','unknown','cancel_requested','failed','cancelled')) OR (p.state='running' AND NEW.state IN ('unknown','cancel_requested','awaiting_review','failed','cancelled')) OR (p.state='cancel_requested' AND NEW.state IN ('unknown','failed','cancelled')) OR (p.state='unknown' AND NEW.state IN ('failed','cancelled')) OR (p.state='awaiting_review' AND NEW.state IN ('accepted','rejected')))))
 OR (NEW.state IN ('reserved','running') AND NOT EXISTS(SELECT 1 FROM delegated_attempt a JOIN resource_lease l ON l.owner_id=a.owner_id AND l.lease_id=a.lease_id JOIN node_identity_epoch n ON n.owner_id=l.owner_id AND n.node_id=l.node_id AND n.epoch=l.epoch
 JOIN delegation_budget b ON b.owner_id=a.owner_id AND b.run_id=a.run_id JOIN run r ON r.owner_id=b.owner_id AND r.run_id=b.run_id JOIN owner_preference_scope s ON s.owner_id=b.owner_id AND s.kind=3 AND s.id=b.session_id
 WHERE a.owner_id=NEW.owner_id AND a.run_id=NEW.run_id AND a.task_id=NEW.task_id AND a.reserved_ms<=NEW.recorded_ms AND l.released_ms IS NULL AND NEW.recorded_ms<l.expires_ms AND n.revoked_ms IS NULL AND s.live=1 AND r.state NOT IN ('completed','failed','cancelled','interrupted')))
 OR (NEW.state IN ('blocked','failed','cancelled','awaiting_review','accepted','rejected') AND EXISTS(SELECT 1 FROM delegated_attempt a JOIN resource_lease l ON l.owner_id=a.owner_id AND l.lease_id=a.lease_id WHERE a.owner_id=NEW.owner_id AND a.run_id=NEW.run_id AND a.task_id=NEW.task_id AND (l.released_ms IS NULL OR l.released_ms>NEW.recorded_ms)))
 OR (NEW.state='awaiting_review' AND NOT EXISTS(SELECT 1 FROM delegated_result a WHERE a.owner_id=NEW.owner_id AND a.run_id=NEW.run_id AND a.task_id=NEW.task_id AND a.recorded_ms<=NEW.recorded_ms))
 OR (NEW.state IN ('accepted','rejected','failed') AND NEW.evidence_hash IS NULL)
BEGIN SELECT RAISE(ABORT,'delegated event unavailable'); END;
CREATE TRIGGER delegation_budget_duplicate BEFORE INSERT ON delegation_budget WHEN EXISTS(SELECT 1 FROM delegation_budget t WHERE t.owner_id=NEW.owner_id AND t.run_id=NEW.run_id) BEGIN SELECT RAISE(ABORT,'identity retained'); END;
CREATE TRIGGER delegation_budget_no_update BEFORE UPDATE ON delegation_budget BEGIN SELECT RAISE(ABORT,'record immutable'); END;
CREATE TRIGGER delegation_budget_no_delete BEFORE DELETE ON delegation_budget BEGIN SELECT RAISE(ABORT,'record retained'); END;
CREATE TRIGGER delegated_task_duplicate BEFORE INSERT ON delegated_task WHEN EXISTS(SELECT 1 FROM delegated_task t WHERE t.owner_id=NEW.owner_id AND t.run_id=NEW.run_id AND t.task_id=NEW.task_id) BEGIN SELECT RAISE(ABORT,'identity retained'); END;
CREATE TRIGGER delegated_task_no_update BEFORE UPDATE ON delegated_task BEGIN SELECT RAISE(ABORT,'record immutable'); END;
CREATE TRIGGER delegated_task_no_delete BEFORE DELETE ON delegated_task BEGIN SELECT RAISE(ABORT,'record retained'); END;
CREATE TRIGGER delegated_dependency_duplicate BEFORE INSERT ON delegated_dependency WHEN EXISTS(SELECT 1 FROM delegated_dependency t WHERE t.owner_id=NEW.owner_id AND t.run_id=NEW.run_id AND t.task_id=NEW.task_id AND t.depends_on=NEW.depends_on) BEGIN SELECT RAISE(ABORT,'identity retained'); END;
CREATE TRIGGER delegated_dependency_no_update BEFORE UPDATE ON delegated_dependency BEGIN SELECT RAISE(ABORT,'record immutable'); END;
CREATE TRIGGER delegated_dependency_no_delete BEFORE DELETE ON delegated_dependency BEGIN SELECT RAISE(ABORT,'record retained'); END;
CREATE TRIGGER delegated_task_seal_duplicate BEFORE INSERT ON delegated_task_seal WHEN EXISTS(SELECT 1 FROM delegated_task_seal t WHERE t.owner_id=NEW.owner_id AND t.run_id=NEW.run_id AND t.task_id=NEW.task_id) BEGIN SELECT RAISE(ABORT,'identity retained'); END;
CREATE TRIGGER delegated_task_seal_no_update BEFORE UPDATE ON delegated_task_seal BEGIN SELECT RAISE(ABORT,'record immutable'); END;
CREATE TRIGGER delegated_task_seal_no_delete BEFORE DELETE ON delegated_task_seal BEGIN SELECT RAISE(ABORT,'record retained'); END;
CREATE TRIGGER delegated_attempt_duplicate BEFORE INSERT ON delegated_attempt WHEN EXISTS(SELECT 1 FROM delegated_attempt t WHERE t.owner_id=NEW.owner_id AND t.run_id=NEW.run_id AND t.task_id=NEW.task_id) BEGIN SELECT RAISE(ABORT,'identity retained'); END;
CREATE TRIGGER delegated_attempt_no_update BEFORE UPDATE ON delegated_attempt BEGIN SELECT RAISE(ABORT,'record immutable'); END;
CREATE TRIGGER delegated_attempt_no_delete BEFORE DELETE ON delegated_attempt BEGIN SELECT RAISE(ABORT,'record retained'); END;
CREATE TRIGGER delegated_event_duplicate BEFORE INSERT ON delegated_event WHEN EXISTS(SELECT 1 FROM delegated_event t WHERE t.owner_id=NEW.owner_id AND t.run_id=NEW.run_id AND t.task_id=NEW.task_id AND t.seq=NEW.seq) BEGIN SELECT RAISE(ABORT,'identity retained'); END;
CREATE TRIGGER delegated_event_no_update BEFORE UPDATE ON delegated_event BEGIN SELECT RAISE(ABORT,'record immutable'); END;
CREATE TRIGGER delegated_event_no_delete BEFORE DELETE ON delegated_event BEGIN SELECT RAISE(ABORT,'record retained'); END;
CREATE TRIGGER delegated_result_duplicate BEFORE INSERT ON delegated_result WHEN EXISTS(SELECT 1 FROM delegated_result t WHERE t.owner_id=NEW.owner_id AND t.run_id=NEW.run_id AND t.task_id=NEW.task_id) BEGIN SELECT RAISE(ABORT,'identity retained'); END;
CREATE TRIGGER delegated_result_no_update BEFORE UPDATE ON delegated_result BEGIN SELECT RAISE(ABORT,'record immutable'); END;
CREATE TRIGGER delegated_result_no_delete BEFORE DELETE ON delegated_result BEGIN SELECT RAISE(ABORT,'record retained'); END;

-- Explicit project consent history. Revocation hides all earlier epochs.
CREATE TABLE memory_consent_revision (
 owner_id TEXT NOT NULL, project_id TEXT NOT NULL, revision_no INTEGER NOT NULL CHECK(revision_no>0),
 enabled INTEGER NOT NULL CHECK(enabled IN (0,1)), actor_ref TEXT NOT NULL CHECK(length(actor_ref) BETWEEN 1 AND 128 AND actor_ref NOT GLOB '*[^a-zA-Z0-9_-]*'), recorded_ms INTEGER NOT NULL CHECK(recorded_ms>=0),
 PRIMARY KEY(owner_id,project_id,revision_no),
 FOREIGN KEY(owner_id,project_id) REFERENCES owner_project(owner_id,project_id)
) STRICT;
CREATE TABLE project_memory_revision (
 owner_id TEXT NOT NULL, project_id TEXT NOT NULL, memory_id TEXT NOT NULL CHECK(length(memory_id) BETWEEN 1 AND 128 AND memory_id NOT GLOB '*[^a-zA-Z0-9_-]*'), revision_no INTEGER NOT NULL CHECK(revision_no>0),
 consent_no INTEGER NOT NULL, kind TEXT NOT NULL CHECK(kind IN ('decision','reference','episodic','semantic')),
 scope_kind INTEGER NOT NULL DEFAULT 2 CHECK(scope_kind=2), namespace TEXT NOT NULL DEFAULT 'artifact' CHECK(namespace='artifact'),
 content_ref TEXT, content_hash BLOB CHECK(length(content_hash)=32), evidence_ref TEXT NOT NULL CHECK(length(evidence_ref) BETWEEN 1 AND 128 AND evidence_ref NOT GLOB '*[^a-zA-Z0-9_-]*'),
 pinned INTEGER NOT NULL CHECK(pinned IN (0,1)), recorded_ms INTEGER NOT NULL CHECK(recorded_ms>=0), expires_ms INTEGER CHECK(expires_ms>recorded_ms),
 deleted INTEGER NOT NULL CHECK(deleted IN (0,1)),
 PRIMARY KEY(owner_id,project_id,memory_id,revision_no),
 FOREIGN KEY(owner_id,project_id,consent_no) REFERENCES memory_consent_revision(owner_id,project_id,revision_no),
 FOREIGN KEY(owner_id,scope_kind,project_id,namespace,content_ref,content_hash) REFERENCES cas_ref(owner_id,scope_kind,scope_id,namespace,object_id,blob_hash),
 CHECK((deleted=0 AND content_ref IS NOT NULL AND content_hash IS NOT NULL) OR (deleted=1 AND content_ref IS NULL AND content_hash IS NULL AND pinned=0 AND expires_ms IS NULL)),
 CHECK(kind<>'decision' OR expires_ms IS NULL)
) STRICT;
-- Consent-current only: callers must filter expires_ms against trusted time.
CREATE VIEW project_memory_consent_current AS
 SELECT m.* FROM project_memory_revision m JOIN memory_consent_revision c ON c.owner_id=m.owner_id AND c.project_id=m.project_id AND c.revision_no=m.consent_no
 JOIN owner_preference_scope s ON s.owner_id=m.owner_id AND s.kind=2 AND s.id=m.project_id
 WHERE s.live=1 AND c.enabled=1 AND m.deleted=0
 AND c.revision_no=(SELECT max(x.revision_no) FROM memory_consent_revision x WHERE x.owner_id=c.owner_id AND x.project_id=c.project_id)
 AND m.revision_no=(SELECT max(x.revision_no) FROM project_memory_revision x WHERE x.owner_id=m.owner_id AND x.project_id=m.project_id AND x.memory_id=m.memory_id);
CREATE TRIGGER memory_consent_birth BEFORE INSERT ON memory_consent_revision
WHEN NEW.revision_no<>coalesce((SELECT max(revision_no) FROM memory_consent_revision WHERE owner_id=NEW.owner_id AND project_id=NEW.project_id),0)+1
 OR NOT EXISTS(SELECT 1 FROM owner_preference_scope s JOIN local_owner l USING(owner_id) WHERE s.owner_id=NEW.owner_id AND s.kind=2 AND s.id=NEW.project_id AND (s.live=1 OR NEW.enabled=0))
 OR EXISTS(SELECT 1 FROM memory_consent_revision c WHERE c.owner_id=NEW.owner_id AND c.project_id=NEW.project_id AND c.revision_no=NEW.revision_no-1 AND (c.recorded_ms>NEW.recorded_ms OR c.enabled=NEW.enabled))
BEGIN SELECT RAISE(ABORT,'memory consent unavailable'); END;
CREATE TRIGGER project_memory_birth BEFORE INSERT ON project_memory_revision
WHEN NEW.revision_no<>coalesce((SELECT max(revision_no) FROM project_memory_revision WHERE owner_id=NEW.owner_id AND project_id=NEW.project_id AND memory_id=NEW.memory_id),0)+1
 OR (NEW.revision_no=1 AND NEW.deleted=1)
 OR EXISTS(SELECT 1 FROM project_memory_revision p WHERE p.owner_id=NEW.owner_id AND p.project_id=NEW.project_id AND p.memory_id=NEW.memory_id AND p.revision_no=NEW.revision_no-1 AND (p.deleted=1 OR p.kind<>NEW.kind OR p.recorded_ms>NEW.recorded_ms OR (NEW.deleted=0 AND p.consent_no<>NEW.consent_no)))
 OR NOT EXISTS(SELECT 1 FROM memory_consent_revision c JOIN owner_preference_scope s ON s.owner_id=c.owner_id AND s.kind=2 AND s.id=c.project_id
 WHERE c.owner_id=NEW.owner_id AND c.project_id=NEW.project_id AND c.revision_no=NEW.consent_no AND c.recorded_ms<=NEW.recorded_ms AND c.revision_no=(SELECT max(x.revision_no) FROM memory_consent_revision x WHERE x.owner_id=c.owner_id AND x.project_id=c.project_id)
 AND (NEW.deleted=1 OR (c.enabled=1 AND s.live=1 AND EXISTS(SELECT 1 FROM cas_ref a WHERE a.owner_id=NEW.owner_id AND a.scope_kind=2 AND a.scope_id=NEW.project_id AND a.namespace='artifact' AND a.object_id=NEW.content_ref AND a.blob_hash=NEW.content_hash AND a.created_ms<=NEW.recorded_ms))))
BEGIN SELECT RAISE(ABORT,'memory revision unavailable'); END;
CREATE TRIGGER memory_consent_revision_duplicate BEFORE INSERT ON memory_consent_revision WHEN EXISTS(SELECT 1 FROM memory_consent_revision t WHERE t.owner_id=NEW.owner_id AND t.project_id=NEW.project_id AND t.revision_no=NEW.revision_no) BEGIN SELECT RAISE(ABORT,'identity retained'); END;
CREATE TRIGGER memory_consent_revision_no_update BEFORE UPDATE ON memory_consent_revision BEGIN SELECT RAISE(ABORT,'record immutable'); END;
CREATE TRIGGER memory_consent_revision_no_delete BEFORE DELETE ON memory_consent_revision BEGIN SELECT RAISE(ABORT,'record retained'); END;
CREATE TRIGGER project_memory_revision_duplicate BEFORE INSERT ON project_memory_revision WHEN EXISTS(SELECT 1 FROM project_memory_revision t WHERE t.owner_id=NEW.owner_id AND t.project_id=NEW.project_id AND t.memory_id=NEW.memory_id AND t.revision_no=NEW.revision_no) BEGIN SELECT RAISE(ABORT,'identity retained'); END;
CREATE TRIGGER project_memory_revision_no_update BEFORE UPDATE ON project_memory_revision BEGIN SELECT RAISE(ABORT,'record immutable'); END;
CREATE TRIGGER project_memory_revision_no_delete BEFORE DELETE ON project_memory_revision BEGIN SELECT RAISE(ABORT,'record retained'); END;
