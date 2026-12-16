-- F05/F06/D40-D52: durable declarations and intent history, NOT an effective
-- policy evaluator, authenticated approval, host dispatch or sandbox.
CREATE TABLE tool_policy_revision (
 owner_id TEXT NOT NULL, scope_kind INTEGER NOT NULL CHECK(scope_kind BETWEEN 0 AND 3), scope_id TEXT NOT NULL,
 revision_no INTEGER NOT NULL CHECK(revision_no>0), policy_hash BLOB NOT NULL CHECK(length(policy_hash)=32), created_ms INTEGER NOT NULL CHECK(created_ms>=0),
 PRIMARY KEY(owner_id,scope_kind,scope_id,revision_no)
) STRICT;
CREATE TABLE tool_policy_rule (
 owner_id TEXT NOT NULL, scope_kind INTEGER NOT NULL, scope_id TEXT NOT NULL, revision_no INTEGER NOT NULL,
 rule_id TEXT NOT NULL CHECK(length(rule_id) BETWEEN 1 AND 128 AND rule_id NOT GLOB '*[^a-zA-Z0-9_-]*'), action TEXT NOT NULL CHECK(action IN ('read','write','execute','network','credential','delete','git_mutation','install')),
 decision TEXT NOT NULL CHECK(decision IN ('deny','ask','allow')), target_hash BLOB CHECK(length(target_hash)=32),
 PRIMARY KEY(owner_id,scope_kind,scope_id,revision_no,rule_id),
 FOREIGN KEY(owner_id,scope_kind,scope_id,revision_no) REFERENCES tool_policy_revision(owner_id,scope_kind,scope_id,revision_no)
) STRICT;
-- A revision is usable only after its complete rule set has been sealed.
CREATE TABLE tool_policy_seal (
 owner_id TEXT NOT NULL, scope_kind INTEGER NOT NULL, scope_id TEXT NOT NULL, revision_no INTEGER NOT NULL,
 sealed_ms INTEGER NOT NULL CHECK(sealed_ms>=0),
 PRIMARY KEY(owner_id,scope_kind,scope_id,revision_no),
 FOREIGN KEY(owner_id,scope_kind,scope_id,revision_no) REFERENCES tool_policy_revision(owner_id,scope_kind,scope_id,revision_no)
) STRICT;
CREATE TABLE tool_call_intent (
 owner_id TEXT NOT NULL, call_id TEXT NOT NULL CHECK(length(call_id) BETWEEN 1 AND 128 AND call_id NOT GLOB '*[^a-zA-Z0-9_-]*'), run_id TEXT NOT NULL, session_id TEXT NOT NULL,
 idempotency_key TEXT NOT NULL CHECK(length(idempotency_key) BETWEEN 1 AND 128 AND idempotency_key NOT GLOB '*[^a-zA-Z0-9_-]*'), tool_id TEXT NOT NULL CHECK(length(tool_id) BETWEEN 1 AND 128 AND tool_id NOT GLOB '*[^a-zA-Z0-9_-]*'), action TEXT NOT NULL CHECK(action IN ('read','write','execute','network','credential','delete','git_mutation','install')),
 schema_hash BLOB NOT NULL CHECK(length(schema_hash)=32), args_hash BLOB NOT NULL CHECK(length(args_hash)=32), target_hash BLOB NOT NULL CHECK(length(target_hash)=32), effective_policy_hash BLOB NOT NULL CHECK(length(effective_policy_hash)=32),
 workspace_revision_hash BLOB CHECK(length(workspace_revision_hash)=32),
 account_epoch INTEGER CHECK(account_epoch>0),
 created_ms INTEGER NOT NULL CHECK(created_ms>=0), deadline_ms INTEGER NOT NULL CHECK(deadline_ms>created_ms),
 PRIMARY KEY(owner_id,call_id), UNIQUE(owner_id,idempotency_key),
 FOREIGN KEY(owner_id,run_id) REFERENCES run_session(owner_id,run_id),
 FOREIGN KEY(owner_id,session_id) REFERENCES conversation_session(owner_id,session_id)
) STRICT;
CREATE TABLE tool_approval (
 owner_id TEXT NOT NULL, approval_id TEXT NOT NULL CHECK(length(approval_id) BETWEEN 1 AND 128 AND approval_id NOT GLOB '*[^a-zA-Z0-9_-]*'), call_id TEXT NOT NULL,
 actor_ref TEXT NOT NULL CHECK(length(actor_ref) BETWEEN 1 AND 128 AND actor_ref NOT GLOB '*[^a-zA-Z0-9_-]*'), decision TEXT NOT NULL CHECK(decision IN ('approved','denied')),
 issued_ms INTEGER NOT NULL CHECK(issued_ms>=0), expires_ms INTEGER NOT NULL CHECK(expires_ms>issued_ms AND expires_ms-issued_ms<=300000),
 PRIMARY KEY(owner_id,approval_id), UNIQUE(owner_id,call_id),
 FOREIGN KEY(owner_id,call_id) REFERENCES tool_call_intent(owner_id,call_id)
) STRICT;
CREATE TABLE tool_call_event (
 owner_id TEXT NOT NULL, call_id TEXT NOT NULL, seq INTEGER NOT NULL CHECK(seq>0),
 state TEXT NOT NULL CHECK(state IN ('denied','dispatch_intent','unknown','succeeded','failed','cancelled')),
 recorded_ms INTEGER NOT NULL CHECK(recorded_ms>=0),
 approval_id TEXT, evidence_hash BLOB CHECK(length(evidence_hash)=32),
 PRIMARY KEY(owner_id,call_id,seq),
 FOREIGN KEY(owner_id,call_id) REFERENCES tool_call_intent(owner_id,call_id),
 FOREIGN KEY(owner_id,approval_id) REFERENCES tool_approval(owner_id,approval_id),
 CHECK((state='dispatch_intent') OR approval_id IS NULL)
) STRICT;
CREATE VIEW tool_call_status AS
 SELECT i.owner_id,i.call_id,i.run_id,coalesce((SELECT e.state FROM tool_call_event e WHERE e.owner_id=i.owner_id AND e.call_id=i.call_id ORDER BY e.seq DESC LIMIT 1),'pending') AS state
 FROM tool_call_intent i;
CREATE TRIGGER tool_policy_revision_birth BEFORE INSERT ON tool_policy_revision
WHEN NOT EXISTS(SELECT 1 FROM owner_preference_scope s JOIN local_owner l USING(owner_id) WHERE s.owner_id=NEW.owner_id AND s.kind=NEW.scope_kind AND s.id=NEW.scope_id AND s.live=1) OR NEW.revision_no<>coalesce((SELECT max(revision_no) FROM tool_policy_revision WHERE owner_id=NEW.owner_id AND scope_kind=NEW.scope_kind AND scope_id=NEW.scope_id),0)+1
 OR EXISTS(SELECT 1 FROM tool_policy_revision p WHERE p.owner_id=NEW.owner_id AND p.scope_kind=NEW.scope_kind AND p.scope_id=NEW.scope_id AND p.revision_no=NEW.revision_no-1 AND (p.created_ms>NEW.created_ms OR NOT EXISTS(SELECT 1 FROM tool_policy_seal s WHERE s.owner_id=p.owner_id AND s.scope_kind=p.scope_kind AND s.scope_id=p.scope_id AND s.revision_no=p.revision_no AND s.sealed_ms<=NEW.created_ms)))
BEGIN SELECT RAISE(ABORT,'policy revision unavailable'); END;
CREATE TRIGGER tool_policy_rule_birth BEFORE INSERT ON tool_policy_rule
WHEN EXISTS(SELECT 1 FROM tool_policy_seal s WHERE s.owner_id=NEW.owner_id AND s.scope_kind=NEW.scope_kind AND s.scope_id=NEW.scope_id AND s.revision_no=NEW.revision_no)
BEGIN SELECT RAISE(ABORT,'policy already sealed'); END;
CREATE TRIGGER tool_policy_seal_birth BEFORE INSERT ON tool_policy_seal
WHEN NOT EXISTS(SELECT 1 FROM tool_policy_revision p WHERE p.owner_id=NEW.owner_id AND p.scope_kind=NEW.scope_kind AND p.scope_id=NEW.scope_id AND p.revision_no=NEW.revision_no AND p.created_ms<=NEW.sealed_ms)
BEGIN SELECT RAISE(ABORT,'policy seal unavailable'); END;
CREATE TRIGGER tool_call_intent_birth BEFORE INSERT ON tool_call_intent
WHEN EXISTS(SELECT 1 FROM tool_call_intent WHERE owner_id=NEW.owner_id AND idempotency_key=NEW.idempotency_key)
 OR NOT EXISTS(SELECT 1 FROM run_session b JOIN run r USING(owner_id,run_id)
 JOIN owner_preference_scope s ON s.owner_id=b.owner_id AND s.kind=3 AND s.id=b.session_id JOIN local_owner l ON l.owner_id=b.owner_id
 WHERE b.owner_id=NEW.owner_id AND b.run_id=NEW.run_id AND b.session_id=NEW.session_id AND s.live=1 AND r.created_ms<=NEW.created_ms AND r.state NOT IN ('completed','failed','cancelled','interrupted'))
BEGIN SELECT RAISE(ABORT,'tool intent unavailable'); END;
CREATE TRIGGER tool_approval_birth BEFORE INSERT ON tool_approval
WHEN EXISTS(SELECT 1 FROM tool_approval WHERE owner_id=NEW.owner_id AND call_id=NEW.call_id)
 OR NOT EXISTS(SELECT 1 FROM tool_call_intent i JOIN tool_call_status s USING(owner_id,call_id)
 WHERE i.owner_id=NEW.owner_id AND i.call_id=NEW.call_id AND s.state='pending' AND NEW.issued_ms>=i.created_ms AND NEW.expires_ms<=i.deadline_ms)
BEGIN SELECT RAISE(ABORT,'approval unavailable'); END;
CREATE TRIGGER tool_call_event_birth BEFORE INSERT ON tool_call_event
WHEN NEW.seq<>coalesce((SELECT max(seq) FROM tool_call_event WHERE owner_id=NEW.owner_id AND call_id=NEW.call_id),0)+1
 OR NOT EXISTS(SELECT 1 FROM tool_call_intent i WHERE i.owner_id=NEW.owner_id AND i.call_id=NEW.call_id AND i.created_ms<=NEW.recorded_ms
 AND (NEW.state<>'dispatch_intent' OR (NEW.recorded_ms<i.deadline_ms
 AND EXISTS(SELECT 1 FROM tool_approval a WHERE a.owner_id=i.owner_id AND a.call_id=i.call_id AND a.approval_id=NEW.approval_id AND a.decision='approved' AND a.issued_ms<=NEW.recorded_ms AND NEW.recorded_ms<a.expires_ms)
 AND EXISTS(SELECT 1 FROM run r JOIN owner_preference_scope s ON s.owner_id=r.owner_id AND s.kind=3 AND s.id=i.session_id WHERE r.owner_id=i.owner_id AND r.run_id=i.run_id AND s.live=1 AND r.state NOT IN ('completed','failed','cancelled','interrupted')))))
 OR (NEW.seq=1 AND NEW.state NOT IN ('denied','cancelled','dispatch_intent'))
 OR (NEW.seq>1 AND NOT EXISTS(SELECT 1 FROM tool_call_event p WHERE p.owner_id=NEW.owner_id AND p.call_id=NEW.call_id AND p.seq=NEW.seq-1 AND p.recorded_ms<=NEW.recorded_ms
 AND ((p.state='dispatch_intent' AND NEW.state IN ('unknown','succeeded','failed','cancelled')) OR (p.state='unknown' AND NEW.state IN ('succeeded','failed','cancelled')))))
 OR (NEW.state IN ('succeeded','failed','cancelled') AND NEW.seq>1 AND NEW.evidence_hash IS NULL)
BEGIN SELECT RAISE(ABORT,'tool event unavailable'); END;
CREATE TRIGGER tool_policy_revision_duplicate BEFORE INSERT ON tool_policy_revision WHEN EXISTS(SELECT 1 FROM tool_policy_revision t WHERE t.owner_id=NEW.owner_id AND t.scope_kind=NEW.scope_kind AND t.scope_id=NEW.scope_id AND t.revision_no=NEW.revision_no) BEGIN SELECT RAISE(ABORT,'identity retained'); END;
CREATE TRIGGER tool_policy_revision_no_update BEFORE UPDATE ON tool_policy_revision BEGIN SELECT RAISE(ABORT,'record immutable'); END;
CREATE TRIGGER tool_policy_revision_no_delete BEFORE DELETE ON tool_policy_revision BEGIN SELECT RAISE(ABORT,'record retained'); END;
CREATE TRIGGER tool_policy_rule_duplicate BEFORE INSERT ON tool_policy_rule WHEN EXISTS(SELECT 1 FROM tool_policy_rule t WHERE t.owner_id=NEW.owner_id AND t.scope_kind=NEW.scope_kind AND t.scope_id=NEW.scope_id AND t.revision_no=NEW.revision_no AND t.rule_id=NEW.rule_id) BEGIN SELECT RAISE(ABORT,'identity retained'); END;
CREATE TRIGGER tool_policy_rule_no_update BEFORE UPDATE ON tool_policy_rule BEGIN SELECT RAISE(ABORT,'record immutable'); END;
CREATE TRIGGER tool_policy_rule_no_delete BEFORE DELETE ON tool_policy_rule BEGIN SELECT RAISE(ABORT,'record retained'); END;
CREATE TRIGGER tool_policy_seal_duplicate BEFORE INSERT ON tool_policy_seal WHEN EXISTS(SELECT 1 FROM tool_policy_seal t WHERE t.owner_id=NEW.owner_id AND t.scope_kind=NEW.scope_kind AND t.scope_id=NEW.scope_id AND t.revision_no=NEW.revision_no) BEGIN SELECT RAISE(ABORT,'identity retained'); END;
CREATE TRIGGER tool_policy_seal_no_update BEFORE UPDATE ON tool_policy_seal BEGIN SELECT RAISE(ABORT,'record immutable'); END;
CREATE TRIGGER tool_policy_seal_no_delete BEFORE DELETE ON tool_policy_seal BEGIN SELECT RAISE(ABORT,'record retained'); END;
CREATE TRIGGER tool_call_intent_duplicate BEFORE INSERT ON tool_call_intent WHEN EXISTS(SELECT 1 FROM tool_call_intent t WHERE t.owner_id=NEW.owner_id AND t.call_id=NEW.call_id) BEGIN SELECT RAISE(ABORT,'identity retained'); END;
CREATE TRIGGER tool_call_intent_no_update BEFORE UPDATE ON tool_call_intent BEGIN SELECT RAISE(ABORT,'record immutable'); END;
CREATE TRIGGER tool_call_intent_no_delete BEFORE DELETE ON tool_call_intent BEGIN SELECT RAISE(ABORT,'record retained'); END;
CREATE TRIGGER tool_approval_duplicate BEFORE INSERT ON tool_approval WHEN EXISTS(SELECT 1 FROM tool_approval t WHERE t.owner_id=NEW.owner_id AND t.approval_id=NEW.approval_id) BEGIN SELECT RAISE(ABORT,'identity retained'); END;
CREATE TRIGGER tool_approval_no_update BEFORE UPDATE ON tool_approval BEGIN SELECT RAISE(ABORT,'record immutable'); END;
CREATE TRIGGER tool_approval_no_delete BEFORE DELETE ON tool_approval BEGIN SELECT RAISE(ABORT,'record retained'); END;
CREATE TRIGGER tool_call_event_duplicate BEFORE INSERT ON tool_call_event WHEN EXISTS(SELECT 1 FROM tool_call_event t WHERE t.owner_id=NEW.owner_id AND t.call_id=NEW.call_id AND t.seq=NEW.seq) BEGIN SELECT RAISE(ABORT,'identity retained'); END;
CREATE TRIGGER tool_call_event_no_update BEFORE UPDATE ON tool_call_event BEGIN SELECT RAISE(ABORT,'record immutable'); END;
CREATE TRIGGER tool_call_event_no_delete BEFORE DELETE ON tool_call_event BEGIN SELECT RAISE(ABORT,'record retained'); END;
