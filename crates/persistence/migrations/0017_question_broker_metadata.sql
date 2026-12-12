-- F06c/F15d: durable question metadata only. Answers are CAS references, not
-- executable approvals or automatic consent. No provider or DAG dispatch.
CREATE TABLE question_request (
 owner_id TEXT NOT NULL, question_id TEXT NOT NULL CHECK(length(question_id) BETWEEN 1 AND 128 AND question_id NOT GLOB '*[^a-zA-Z0-9_-]*'),
 run_id TEXT NOT NULL, session_id TEXT NOT NULL,
 provider_request_id TEXT CHECK(length(provider_request_id) BETWEEN 1 AND 128 AND provider_request_id NOT GLOB '*[^a-zA-Z0-9_-]*'),
 workspace_revision_hash BLOB CHECK(length(workspace_revision_hash)=32),
 scope_kind INTEGER NOT NULL DEFAULT 3 CHECK(scope_kind=3), namespace TEXT NOT NULL DEFAULT 'artifact' CHECK(namespace='artifact'),
 spec_ref TEXT NOT NULL, spec_hash BLOB NOT NULL CHECK(length(spec_hash)=32),
 created_ms INTEGER NOT NULL CHECK(created_ms>=0), expires_ms INTEGER CHECK(expires_ms>created_ms),
 updated_ms INTEGER NOT NULL CHECK(updated_ms>=created_ms),
 state TEXT NOT NULL DEFAULT 'pending' CHECK(state IN ('pending','answered','cancelled','expired','resumed','failed')),
 PRIMARY KEY(owner_id,question_id), UNIQUE(owner_id,question_id,session_id),
 FOREIGN KEY(owner_id,run_id) REFERENCES run_session(owner_id,run_id),
 FOREIGN KEY(owner_id,session_id) REFERENCES conversation_session(owner_id,session_id),
 FOREIGN KEY(owner_id,scope_kind,session_id,namespace,spec_ref,spec_hash) REFERENCES cas_ref(owner_id,scope_kind,scope_id,namespace,object_id,blob_hash)
) STRICT;
CREATE INDEX question_pending_expiry ON question_request(expires_ms) WHERE state='pending' AND expires_ms IS NOT NULL;
CREATE TABLE question_blocker (
 owner_id TEXT NOT NULL, question_id TEXT NOT NULL,
 task_id TEXT NOT NULL CHECK(length(task_id) BETWEEN 1 AND 128 AND task_id NOT GLOB '*[^a-zA-Z0-9_-]*'),
 PRIMARY KEY(owner_id,question_id,task_id),
 FOREIGN KEY(owner_id,question_id) REFERENCES question_request(owner_id,question_id)
) STRICT;
CREATE TABLE question_answer (
 owner_id TEXT NOT NULL, question_id TEXT NOT NULL, session_id TEXT NOT NULL,
 version INTEGER NOT NULL CHECK(version>0),
 idempotency_key TEXT NOT NULL CHECK(length(idempotency_key) BETWEEN 1 AND 128 AND idempotency_key NOT GLOB '*[^a-zA-Z0-9_-]*'),
 scope_kind INTEGER NOT NULL DEFAULT 3 CHECK(scope_kind=3), namespace TEXT NOT NULL DEFAULT 'artifact' CHECK(namespace='artifact'),
 answer_ref TEXT NOT NULL, answer_hash BLOB NOT NULL CHECK(length(answer_hash)=32),
 answered_ms INTEGER NOT NULL CHECK(answered_ms>=0), complete INTEGER NOT NULL CHECK(complete IN (0,1)),
 PRIMARY KEY(owner_id,question_id,version), UNIQUE(owner_id,idempotency_key),
 FOREIGN KEY(owner_id,question_id,session_id) REFERENCES question_request(owner_id,question_id,session_id),
 FOREIGN KEY(owner_id,scope_kind,session_id,namespace,answer_ref,answer_hash) REFERENCES cas_ref(owner_id,scope_kind,scope_id,namespace,object_id,blob_hash)
) STRICT;
CREATE UNIQUE INDEX question_one_complete ON question_answer(owner_id,question_id) WHERE complete=1;
CREATE TRIGGER question_request_birth BEFORE INSERT ON question_request
WHEN NEW.state<>'pending' OR NEW.updated_ms<>NEW.created_ms OR EXISTS(SELECT 1 FROM question_request WHERE owner_id=NEW.owner_id AND question_id=NEW.question_id)
 OR NOT EXISTS(SELECT 1 FROM run_session b JOIN run r USING(owner_id,run_id)
 JOIN owner_preference_scope s ON s.owner_id=b.owner_id AND s.kind=3 AND s.id=b.session_id
 JOIN local_owner l ON l.owner_id=b.owner_id WHERE b.owner_id=NEW.owner_id AND b.run_id=NEW.run_id AND b.session_id=NEW.session_id
 AND s.live=1 AND r.created_ms<=NEW.created_ms AND r.state NOT IN ('completed','failed','cancelled','interrupted'))
 OR NOT EXISTS(SELECT 1 FROM cas_ref c WHERE c.owner_id=NEW.owner_id AND c.scope_kind=3 AND c.scope_id=NEW.session_id AND c.namespace='artifact' AND c.object_id=NEW.spec_ref AND c.blob_hash=NEW.spec_hash AND c.created_ms<=NEW.created_ms)
BEGIN SELECT RAISE(ABORT,'question unavailable'); END;
CREATE TRIGGER question_request_transition BEFORE UPDATE ON question_request
WHEN NEW.owner_id<>OLD.owner_id OR NEW.question_id<>OLD.question_id OR NEW.run_id<>OLD.run_id OR NEW.session_id<>OLD.session_id
 OR NEW.provider_request_id IS NOT OLD.provider_request_id OR NEW.workspace_revision_hash IS NOT OLD.workspace_revision_hash
 OR NEW.scope_kind<>OLD.scope_kind OR NEW.namespace<>OLD.namespace OR NEW.spec_ref<>OLD.spec_ref OR NEW.spec_hash<>OLD.spec_hash
 OR NEW.created_ms<>OLD.created_ms OR NEW.expires_ms IS NOT OLD.expires_ms OR NEW.updated_ms<OLD.updated_ms
 OR NOT ((OLD.state='pending' AND NEW.state IN ('answered','cancelled','expired')) OR (OLD.state='answered' AND NEW.state IN ('resumed','failed')))
 OR (NEW.state='answered' AND NOT EXISTS(SELECT 1 FROM question_answer a WHERE a.owner_id=OLD.owner_id AND a.question_id=OLD.question_id AND a.complete=1 AND a.answered_ms=NEW.updated_ms))
 OR (NEW.state='expired' AND (OLD.expires_ms IS NULL OR NEW.updated_ms<OLD.expires_ms))
 OR EXISTS(SELECT 1 FROM question_answer a WHERE a.owner_id=OLD.owner_id AND a.question_id=OLD.question_id AND a.answered_ms>NEW.updated_ms)
BEGIN SELECT RAISE(ABORT,'question transition unavailable'); END;
CREATE TRIGGER question_request_no_delete BEFORE DELETE ON question_request BEGIN SELECT RAISE(ABORT,'question history retained'); END;
CREATE TRIGGER question_blocker_birth BEFORE INSERT ON question_blocker
WHEN EXISTS(SELECT 1 FROM question_blocker WHERE owner_id=NEW.owner_id AND question_id=NEW.question_id AND task_id=NEW.task_id)
 OR NOT EXISTS(SELECT 1 FROM question_request q WHERE q.owner_id=NEW.owner_id AND q.question_id=NEW.question_id AND q.state='pending')
 OR EXISTS(SELECT 1 FROM question_answer a WHERE a.owner_id=NEW.owner_id AND a.question_id=NEW.question_id)
BEGIN SELECT RAISE(ABORT,'question blocker unavailable'); END;
CREATE TRIGGER question_blocker_no_update BEFORE UPDATE ON question_blocker BEGIN SELECT RAISE(ABORT,'question blocker immutable'); END;
CREATE TRIGGER question_blocker_no_delete BEFORE DELETE ON question_blocker BEGIN SELECT RAISE(ABORT,'question blocker retained'); END;
CREATE TRIGGER question_answer_birth BEFORE INSERT ON question_answer
WHEN EXISTS(SELECT 1 FROM question_answer WHERE owner_id=NEW.owner_id AND idempotency_key=NEW.idempotency_key)
 OR NEW.version<>coalesce((SELECT max(version) FROM question_answer WHERE owner_id=NEW.owner_id AND question_id=NEW.question_id),0)+1
 OR EXISTS(SELECT 1 FROM question_answer WHERE owner_id=NEW.owner_id AND question_id=NEW.question_id AND (complete=1 OR answered_ms>NEW.answered_ms))
 OR NOT EXISTS(SELECT 1 FROM question_request q JOIN owner_preference_scope s ON s.owner_id=q.owner_id AND s.kind=3 AND s.id=q.session_id
 JOIN run r ON r.owner_id=q.owner_id AND r.run_id=q.run_id
 WHERE q.owner_id=NEW.owner_id AND q.question_id=NEW.question_id AND q.session_id=NEW.session_id AND q.state='pending' AND s.live=1
 AND r.state NOT IN ('completed','failed','cancelled','interrupted') AND NEW.answered_ms>=q.updated_ms AND (q.expires_ms IS NULL OR NEW.answered_ms<q.expires_ms))
 OR NOT EXISTS(SELECT 1 FROM cas_ref c WHERE c.owner_id=NEW.owner_id AND c.scope_kind=3 AND c.scope_id=NEW.session_id AND c.namespace='artifact' AND c.object_id=NEW.answer_ref AND c.blob_hash=NEW.answer_hash AND c.created_ms<=NEW.answered_ms)
BEGIN SELECT RAISE(ABORT,'question answer unavailable'); END;
CREATE TRIGGER question_complete AFTER INSERT ON question_answer WHEN NEW.complete=1
BEGIN UPDATE question_request SET state='answered',updated_ms=NEW.answered_ms WHERE owner_id=NEW.owner_id AND question_id=NEW.question_id; END;
CREATE TRIGGER question_answer_no_update BEFORE UPDATE ON question_answer BEGIN SELECT RAISE(ABORT,'answer history immutable'); END;
CREATE TRIGGER question_answer_no_delete BEFORE DELETE ON question_answer BEGIN SELECT RAISE(ABORT,'answer history retained'); END;
