-- F06c/F15d: exact local question gates and explicit DAG cancellation.
-- No suspended process, provider callback, grant or physical release.
CREATE TABLE delegation_cancel (
 owner_id TEXT NOT NULL, run_id TEXT NOT NULL, expected_ordinal INTEGER NOT NULL CHECK(expected_ordinal BETWEEN 0 AND 128),
 evidence_hash BLOB NOT NULL CHECK(length(evidence_hash)=32), recorded_ms INTEGER NOT NULL CHECK(recorded_ms>=0),
 PRIMARY KEY(owner_id,run_id), FOREIGN KEY(owner_id,run_id) REFERENCES delegation_budget(owner_id,run_id)
) STRICT;
CREATE TRIGGER delegation_cancel_birth BEFORE INSERT ON delegation_cancel
WHEN NOT EXISTS(SELECT 1 FROM delegation_budget b JOIN run r USING(owner_id,run_id)
 JOIN owner_preference_scope s ON s.owner_id=b.owner_id AND s.kind=3 AND s.id=b.session_id
 WHERE b.owner_id=NEW.owner_id AND b.run_id=NEW.run_id AND s.live=1 AND r.last_ms<=NEW.recorded_ms
 AND b.created_ms<=NEW.recorded_ms)
 OR NEW.expected_ordinal<>coalesce((SELECT max(ordinal) FROM delegated_task WHERE owner_id=NEW.owner_id AND run_id=NEW.run_id),0)
 OR EXISTS(SELECT 1 FROM delegated_task t WHERE t.owner_id=NEW.owner_id AND t.run_id=NEW.run_id AND (t.created_ms>NEW.recorded_ms OR NOT EXISTS(SELECT 1 FROM delegated_task_seal z WHERE z.owner_id=t.owner_id AND z.run_id=t.run_id AND z.task_id=t.task_id AND z.sealed_ms<=NEW.recorded_ms)))
 OR EXISTS(SELECT 1 FROM delegated_event e WHERE e.owner_id=NEW.owner_id AND e.run_id=NEW.run_id AND e.recorded_ms>NEW.recorded_ms)
BEGIN SELECT RAISE(ABORT,'delegation cancellation unavailable'); END;
CREATE TRIGGER delegation_cancel_no_update BEFORE UPDATE ON delegation_cancel BEGIN SELECT RAISE(ABORT,'cancel immutable'); END;
CREATE TRIGGER delegation_cancel_no_delete BEFORE DELETE ON delegation_cancel BEGIN SELECT RAISE(ABORT,'cancel retained'); END;
CREATE TRIGGER delegation_cancel_task_guard BEFORE INSERT ON delegated_task
WHEN EXISTS(SELECT 1 FROM delegation_cancel c WHERE c.owner_id=NEW.owner_id AND c.run_id=NEW.run_id)
BEGIN SELECT RAISE(ABORT,'delegation cancelled'); END;
CREATE TABLE delegated_question_gate (
 owner_id TEXT NOT NULL, run_id TEXT NOT NULL, task_id TEXT NOT NULL, question_id TEXT NOT NULL,
 PRIMARY KEY(owner_id,run_id,task_id,question_id),
 FOREIGN KEY(owner_id,run_id,task_id) REFERENCES delegated_task_seal(owner_id,run_id,task_id),
 FOREIGN KEY(owner_id,question_id,task_id) REFERENCES question_blocker(owner_id,question_id,task_id)
) STRICT;
CREATE TRIGGER delegated_question_gate_birth BEFORE INSERT ON delegated_question_gate
WHEN NOT EXISTS(SELECT 1 FROM question_request q JOIN delegation_budget b ON b.owner_id=q.owner_id AND b.run_id=q.run_id AND b.session_id=q.session_id
 JOIN delegated_task t ON t.owner_id=b.owner_id AND t.run_id=b.run_id
 JOIN delegated_task_seal z ON z.owner_id=t.owner_id AND z.run_id=t.run_id AND z.task_id=t.task_id
 JOIN delegated_task_status s ON s.owner_id=t.owner_id AND s.run_id=t.run_id AND s.task_id=t.task_id
 JOIN workspace_revision w ON w.owner_id=b.owner_id AND w.workspace_id=b.workspace_id AND w.revision_id=b.revision_id
 JOIN owner_preference_scope o ON o.owner_id=b.owner_id AND o.kind=3 AND o.id=b.session_id AND o.live=1 AND o.workspace_id=b.workspace_id
 JOIN run r ON r.owner_id=b.owner_id AND r.run_id=b.run_id
 WHERE q.owner_id=NEW.owner_id AND q.question_id=NEW.question_id AND q.run_id=NEW.run_id AND t.task_id=NEW.task_id
 AND q.state='pending' AND q.provider_request_id IS NULL AND q.workspace_revision_hash=w.manifest_hash
 AND z.sealed_ms<=q.created_ms AND q.created_ms<t.deadline_ms AND q.created_ms<b.deadline_ms AND r.last_ms<=q.created_ms
 AND r.state NOT IN ('completed','failed','cancelled','interrupted') AND s.state='queued' AND t.access='read_only'
 AND w.revision_id=(SELECT x.revision_id FROM workspace_revision x WHERE x.owner_id=b.owner_id AND x.workspace_id=b.workspace_id ORDER BY x.epoch DESC,x.seq DESC LIMIT 1))
 OR EXISTS(SELECT 1 FROM delegation_cancel c WHERE c.owner_id=NEW.owner_id AND c.run_id=NEW.run_id)
 OR EXISTS(SELECT 1 FROM delegated_attempt a WHERE a.owner_id=NEW.owner_id AND a.run_id=NEW.run_id AND a.task_id=NEW.task_id)
 OR (SELECT count(*) FROM delegated_question_gate g WHERE g.owner_id=NEW.owner_id AND g.run_id=NEW.run_id AND g.task_id=NEW.task_id)>=16
 OR ((SELECT count(DISTINCT g.question_id) FROM delegated_question_gate g WHERE g.owner_id=NEW.owner_id AND g.run_id=NEW.run_id)>=128
    AND NOT EXISTS(SELECT 1 FROM delegated_question_gate g WHERE g.owner_id=NEW.owner_id AND g.run_id=NEW.run_id AND g.question_id=NEW.question_id))
BEGIN SELECT RAISE(ABORT,'question gate unavailable'); END;
CREATE TRIGGER delegated_question_gate_no_update BEFORE UPDATE ON delegated_question_gate BEGIN SELECT RAISE(ABORT,'question gate immutable'); END;
CREATE TRIGGER delegated_question_gate_no_delete BEFORE DELETE ON delegated_question_gate BEGIN SELECT RAISE(ABORT,'question gate retained'); END;
CREATE TRIGGER delegated_question_blocker_guard BEFORE INSERT ON question_blocker
WHEN EXISTS(SELECT 1 FROM delegated_question_gate g WHERE g.owner_id=NEW.owner_id AND g.question_id=NEW.question_id)
BEGIN SELECT RAISE(ABORT,'managed question blockers sealed'); END;
CREATE TABLE delegated_question_resume (
 owner_id TEXT NOT NULL, question_id TEXT NOT NULL, answer_version INTEGER NOT NULL CHECK(answer_version>0),
 answer_hash BLOB NOT NULL CHECK(length(answer_hash)=32), evidence_hash BLOB NOT NULL CHECK(length(evidence_hash)=32),
 recorded_ms INTEGER NOT NULL CHECK(recorded_ms>=0),
 PRIMARY KEY(owner_id,question_id),
 FOREIGN KEY(owner_id,question_id,answer_version) REFERENCES question_answer(owner_id,question_id,version)
) STRICT;
CREATE TRIGGER delegated_question_resume_birth BEFORE INSERT ON delegated_question_resume
WHEN NOT EXISTS(SELECT 1 FROM question_request q JOIN question_answer a USING(owner_id,question_id)
 JOIN delegation_budget b ON b.owner_id=q.owner_id AND b.run_id=q.run_id AND b.session_id=q.session_id
 JOIN run r ON r.owner_id=b.owner_id AND r.run_id=b.run_id
 JOIN owner_preference_scope s ON s.owner_id=b.owner_id AND s.kind=3 AND s.id=b.session_id AND s.live=1 AND s.workspace_id=b.workspace_id
 JOIN workspace_revision w ON w.owner_id=b.owner_id AND w.workspace_id=b.workspace_id AND w.revision_id=b.revision_id
 WHERE q.owner_id=NEW.owner_id AND q.question_id=NEW.question_id AND q.state='answered' AND a.version=NEW.answer_version
 AND a.complete=1 AND a.answer_hash=NEW.answer_hash AND a.answered_ms<=NEW.recorded_ms AND q.updated_ms<=NEW.recorded_ms
 AND (q.expires_ms IS NULL OR NEW.recorded_ms<q.expires_ms) AND b.deadline_ms>NEW.recorded_ms AND r.last_ms<=NEW.recorded_ms
 AND r.state NOT IN ('completed','failed','cancelled','interrupted') AND q.workspace_revision_hash=w.manifest_hash
 AND w.revision_id=(SELECT x.revision_id FROM workspace_revision x WHERE x.owner_id=b.owner_id AND x.workspace_id=b.workspace_id ORDER BY x.epoch DESC,x.seq DESC LIMIT 1)
 AND NOT EXISTS(SELECT 1 FROM delegation_cancel c WHERE c.owner_id=b.owner_id AND c.run_id=b.run_id)
 AND EXISTS(SELECT 1 FROM delegated_question_gate g JOIN delegated_task_status t USING(owner_id,run_id,task_id)
 JOIN delegated_task d USING(owner_id,run_id,task_id)
 WHERE g.owner_id=q.owner_id AND g.question_id=q.question_id AND t.state='queued' AND d.deadline_ms>NEW.recorded_ms))
 OR EXISTS(SELECT 1 FROM question_blocker k WHERE k.owner_id=NEW.owner_id AND k.question_id=NEW.question_id
 AND NOT EXISTS(SELECT 1 FROM delegated_question_gate g WHERE g.owner_id=k.owner_id AND g.question_id=k.question_id AND g.task_id=k.task_id))
BEGIN SELECT RAISE(ABORT,'question resume unavailable'); END;
CREATE TRIGGER delegated_question_resume_no_update BEFORE UPDATE ON delegated_question_resume BEGIN SELECT RAISE(ABORT,'resume immutable'); END;
CREATE TRIGGER delegated_question_resume_no_delete BEFORE DELETE ON delegated_question_resume BEGIN SELECT RAISE(ABORT,'resume retained'); END;
CREATE TRIGGER delegated_question_resume_guard BEFORE UPDATE ON question_request
WHEN NEW.state='resumed' AND EXISTS(SELECT 1 FROM delegated_question_gate g WHERE g.owner_id=NEW.owner_id AND g.question_id=NEW.question_id)
 AND NOT EXISTS(SELECT 1 FROM delegated_question_resume a WHERE a.owner_id=NEW.owner_id AND a.question_id=NEW.question_id AND a.recorded_ms=NEW.updated_ms)
BEGIN SELECT RAISE(ABORT,'managed resume receipt required'); END;
CREATE VIEW delegated_question_state AS
 SELECT g.owner_id,g.run_id,g.task_id,g.question_id,q.state,q.created_ms,q.updated_ms,q.expires_ms,a.recorded_ms AS resumed_ms,
 CASE WHEN q.state IN ('cancelled','expired','failed') THEN 'blocked'
 WHEN q.state='resumed' AND a.question_id IS NOT NULL THEN 'ready' ELSE 'waiting' END AS gate_state
 FROM delegated_question_gate g JOIN question_request q USING(owner_id,question_id)
 LEFT JOIN delegated_question_resume a USING(owner_id,question_id);
CREATE TRIGGER delegation_workflow_event_guard BEFORE INSERT ON delegated_event
WHEN NEW.state IN ('reserved','running','awaiting_review','accepted')
 AND (EXISTS(SELECT 1 FROM delegation_cancel c WHERE c.owner_id=NEW.owner_id AND c.run_id=NEW.run_id)
 OR EXISTS(SELECT 1 FROM delegated_question_state g WHERE g.owner_id=NEW.owner_id AND g.run_id=NEW.run_id AND g.task_id=NEW.task_id
 AND (g.gate_state<>'ready' OR g.resumed_ms>NEW.recorded_ms)))
BEGIN SELECT RAISE(ABORT,'delegated workflow blocked'); END;
