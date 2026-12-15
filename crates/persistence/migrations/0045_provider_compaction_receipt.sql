-- F01/F13: immutable, local maintenance receipt; no chat turn or resume grant.
CREATE TABLE provider_compaction_receipt (
 owner_id TEXT NOT NULL, run_id TEXT NOT NULL, session_id TEXT NOT NULL, previous_run_id TEXT NOT NULL,
 terminal_seq INTEGER NOT NULL CHECK(terminal_seq>0),
 outcome TEXT NOT NULL CHECK(outcome IN ('completed','completed_unmeasured','no_reduction')),
 before_tokens INTEGER CHECK(before_tokens BETWEEN 0 AND 1000000000),
 after_tokens INTEGER CHECK(after_tokens BETWEEN 0 AND 1000000000),
 checkpoint_before BLOB NOT NULL CHECK(length(checkpoint_before)=32 AND checkpoint_before<>zeroblob(32)),
 checkpoint_after BLOB NOT NULL CHECK(length(checkpoint_after)=32 AND checkpoint_after<>zeroblob(32)),
 runtime_generation INTEGER NOT NULL CHECK(runtime_generation>0), observed_ms INTEGER NOT NULL CHECK(observed_ms>=0),
 PRIMARY KEY(owner_id,run_id),
 FOREIGN KEY(owner_id,run_id,terminal_seq) REFERENCES run_event(owner_id,run_id,seq),
 FOREIGN KEY(owner_id,previous_run_id) REFERENCES run_session(owner_id,run_id),
 FOREIGN KEY(owner_id,session_id) REFERENCES provider_session_binding(owner_id,session_id),
 CHECK(run_id<>previous_run_id AND checkpoint_before<>checkpoint_after),
 CHECK((outcome='completed_unmeasured' AND (before_tokens IS NULL OR after_tokens IS NULL))
 OR (outcome='no_reduction' AND before_tokens IS NOT NULL AND after_tokens IS NOT NULL)
 OR (outcome='completed' AND before_tokens IS NOT NULL AND after_tokens IS NOT NULL AND after_tokens<before_tokens))
) STRICT;
CREATE TRIGGER provider_compaction_birth BEFORE INSERT ON provider_compaction_receipt
WHEN NOT EXISTS(SELECT 1 FROM run_session s JOIN run_session p ON p.owner_id=s.owner_id AND p.session_id=s.session_id
 JOIN run_event e ON e.owner_id=s.owner_id AND e.run_id=s.run_id
 JOIN run r ON r.owner_id=s.owner_id AND r.run_id=s.run_id
 JOIN run q ON q.owner_id=p.owner_id AND q.run_id=p.run_id
 JOIN provider_session_binding b ON b.owner_id=s.owner_id AND b.session_id=s.session_id
 JOIN provider_account_epoch a ON a.owner_id=b.owner_id AND a.account_id=b.account_id AND a.epoch=b.epoch
 WHERE s.owner_id=NEW.owner_id AND s.session_id=NEW.session_id AND s.run_id=NEW.run_id AND p.run_id=NEW.previous_run_id
 AND e.seq=NEW.terminal_seq AND e.state='completed' AND r.state='completed' AND r.last_seq=e.seq
 AND q.state IN ('completed','failed','cancelled') AND NEW.observed_ms BETWEEN r.created_ms AND e.timestamp_ms
 AND a.provider='codex' AND a.billing_kind='subscription')
 OR EXISTS(SELECT 1 FROM provider_turn_binding t WHERE t.owner_id=NEW.owner_id AND t.run_id=NEW.run_id)
BEGIN SELECT RAISE(ABORT,'compaction receipt unavailable'); END;
CREATE TRIGGER provider_compaction_duplicate BEFORE INSERT ON provider_compaction_receipt
WHEN EXISTS(SELECT 1 FROM provider_compaction_receipt WHERE owner_id=NEW.owner_id AND run_id=NEW.run_id)
BEGIN SELECT RAISE(ABORT,'receipt retained'); END;
CREATE TRIGGER provider_compaction_no_update BEFORE UPDATE ON provider_compaction_receipt BEGIN SELECT RAISE(ABORT,'receipt immutable'); END;
CREATE TRIGGER provider_compaction_no_delete BEFORE DELETE ON provider_compaction_receipt BEGIN SELECT RAISE(ABORT,'receipt retained'); END;
