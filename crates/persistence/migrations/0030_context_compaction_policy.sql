-- F07b offline policy and reservation journal. No execution grant.
CREATE TABLE context_compaction_policy (
 owner_id TEXT NOT NULL, session_id TEXT NOT NULL, revision_no INTEGER NOT NULL CHECK(revision_no>0),
 model_hash BLOB NOT NULL CHECK(length(model_hash)=32),
 tokenizer_hash BLOB NOT NULL CHECK(length(tokenizer_hash)=32),
 template_tools_hash BLOB NOT NULL CHECK(length(template_tools_hash)=32),
 account_id TEXT, account_epoch INTEGER, capability_revision INTEGER,
 mode TEXT NOT NULL CHECK(mode IN ('native','manual','absolute','percent')),
 threshold_value INTEGER, cooldown_ms INTEGER NOT NULL CHECK(cooldown_ms>0),
 min_reduction_percent INTEGER NOT NULL CHECK(min_reduction_percent BETWEEN 1 AND 100),
 max_attempts INTEGER NOT NULL CHECK(max_attempts BETWEEN 1 AND 128),
 created_ms INTEGER NOT NULL CHECK(created_ms>=0),
 PRIMARY KEY(owner_id,session_id,revision_no),
 FOREIGN KEY(owner_id,session_id) REFERENCES conversation_session(owner_id,session_id),
 FOREIGN KEY(owner_id,account_id,account_epoch,capability_revision) REFERENCES provider_capability_revision(owner_id,account_id,epoch,revision_no),
 CHECK((account_id IS NULL AND account_epoch IS NULL AND capability_revision IS NULL) OR
 (account_id IS NOT NULL AND account_epoch IS NOT NULL AND capability_revision IS NOT NULL)),
 CHECK((mode IN ('native','manual') AND threshold_value IS NULL) OR
 (mode='absolute' AND threshold_value IS NOT NULL AND threshold_value>0) OR
 (mode='percent' AND threshold_value IS NOT NULL AND threshold_value BETWEEN 1 AND 100))
) STRICT;
CREATE VIEW context_compaction_policy_current AS
 SELECT p.*,coalesce(a.provider,'local') AS provider_kind,c.expires_ms AS capability_expires_ms,c.observed_ms AS capability_observed_ms
 FROM context_compaction_policy p
 JOIN owner_preference_scope s ON s.owner_id=p.owner_id AND s.kind=3 AND s.id=p.session_id AND s.live=1
 LEFT JOIN provider_session_binding b ON b.owner_id=p.owner_id AND b.session_id=p.session_id
 LEFT JOIN provider_account_epoch a ON a.owner_id=b.owner_id AND a.account_id=b.account_id AND a.epoch=b.epoch
 LEFT JOIN provider_capability_revision c ON c.owner_id=p.owner_id AND c.account_id=p.account_id AND c.epoch=p.account_epoch AND c.revision_no=p.capability_revision
 WHERE p.revision_no=(SELECT max(q.revision_no) FROM context_compaction_policy q WHERE q.owner_id=p.owner_id AND q.session_id=p.session_id)
 AND ((b.account_id IS NULL AND p.account_id IS NULL) OR
 (a.revoked_ms IS NULL AND a.billing_kind<>'api' AND p.account_id=b.account_id AND p.account_epoch=b.epoch
 AND c.revision_no=(SELECT max(q.revision_no) FROM provider_capability_revision q WHERE q.owner_id=c.owner_id AND q.account_id=c.account_id AND q.epoch=c.epoch)));
CREATE TRIGGER context_compaction_policy_birth BEFORE INSERT ON context_compaction_policy
WHEN NEW.revision_no<>coalesce((SELECT max(revision_no) FROM context_compaction_policy WHERE owner_id=NEW.owner_id AND session_id=NEW.session_id),0)+1
 OR NOT EXISTS(SELECT 1 FROM owner_preference_scope s JOIN conversation_session cs ON cs.owner_id=s.owner_id AND cs.session_id=s.id WHERE s.owner_id=NEW.owner_id AND s.kind=3 AND s.id=NEW.session_id AND s.live=1 AND cs.created_ms<=NEW.created_ms)
 OR EXISTS(SELECT 1 FROM context_compaction_policy p WHERE p.owner_id=NEW.owner_id AND p.session_id=NEW.session_id AND p.created_ms>NEW.created_ms)
 OR NOT (
 (NEW.account_id IS NULL AND NOT EXISTS(SELECT 1 FROM provider_session_binding b WHERE b.owner_id=NEW.owner_id AND b.session_id=NEW.session_id)) OR
 EXISTS(SELECT 1 FROM provider_session_binding b JOIN provider_account_epoch a USING(owner_id,account_id,epoch)
 JOIN provider_capability_revision c USING(owner_id,account_id,epoch)
 WHERE b.owner_id=NEW.owner_id AND b.session_id=NEW.session_id AND b.account_id=NEW.account_id AND b.epoch=NEW.account_epoch
 AND b.created_ms<=NEW.created_ms AND a.revoked_ms IS NULL AND a.billing_kind<>'api'
 AND c.revision_no=NEW.capability_revision AND c.observed_ms<=NEW.created_ms AND (c.expires_ms IS NULL OR c.expires_ms>NEW.created_ms)
 AND c.revision_no=(SELECT max(q.revision_no) FROM provider_capability_revision q WHERE q.owner_id=c.owner_id AND q.account_id=c.account_id AND q.epoch=c.epoch)))
BEGIN SELECT RAISE(ABORT,'compaction policy unavailable'); END;
CREATE TRIGGER context_compaction_policy_no_update BEFORE UPDATE ON context_compaction_policy BEGIN SELECT RAISE(ABORT,'policy immutable'); END;
CREATE TRIGGER context_compaction_policy_no_delete BEFORE DELETE ON context_compaction_policy BEGIN SELECT RAISE(ABORT,'policy retained'); END;
CREATE TABLE context_compaction_attempt (
 owner_id TEXT NOT NULL, session_id TEXT NOT NULL, attempt_id TEXT NOT NULL CHECK(length(attempt_id) BETWEEN 1 AND 128 AND attempt_id NOT GLOB '*[^a-zA-Z0-9_-]*'),
 policy_revision INTEGER NOT NULL, before_no INTEGER NOT NULL,
 manual INTEGER NOT NULL CHECK(manual IN (0,1)),
 created_ms INTEGER NOT NULL CHECK(created_ms>=0), deadline_ms INTEGER NOT NULL CHECK(deadline_ms>created_ms),
 state TEXT NOT NULL DEFAULT 'reserved' CHECK(state IN ('reserved','unknown','failed','succeeded')),
 updated_ms INTEGER NOT NULL CHECK(updated_ms>=created_ms),
 evidence_ref TEXT CHECK(evidence_ref IS NULL OR (length(evidence_ref) BETWEEN 1 AND 128 AND evidence_ref NOT GLOB '*[^a-zA-Z0-9_-]*')),
 after_no INTEGER,
 PRIMARY KEY(owner_id,session_id,attempt_id), UNIQUE(owner_id,attempt_id), UNIQUE(owner_id,session_id,before_no),
 FOREIGN KEY(owner_id,session_id,policy_revision) REFERENCES context_compaction_policy(owner_id,session_id,revision_no),
 FOREIGN KEY(owner_id,session_id,before_no) REFERENCES context_receipt(owner_id,session_id,revision_no),
 FOREIGN KEY(owner_id,session_id,after_no) REFERENCES context_receipt(owner_id,session_id,revision_no),
 CHECK((state IN ('reserved','unknown') AND evidence_ref IS NULL AND after_no IS NULL) OR
 (state='failed' AND evidence_ref IS NOT NULL AND after_no IS NULL) OR
 (state='succeeded' AND evidence_ref IS NOT NULL AND after_no IS NOT NULL AND after_no=before_no+1))
) STRICT;
CREATE UNIQUE INDEX context_compaction_attempt_open ON context_compaction_attempt(owner_id,session_id) WHERE state IN ('reserved','unknown');
CREATE TRIGGER context_compaction_attempt_birth BEFORE INSERT ON context_compaction_attempt
WHEN NEW.state<>'reserved' OR NEW.updated_ms<>NEW.created_ms
 OR EXISTS(SELECT 1 FROM context_compaction_attempt x WHERE x.owner_id=NEW.owner_id AND (x.attempt_id=NEW.attempt_id OR (x.session_id=NEW.session_id AND (x.before_no=NEW.before_no OR x.state IN ('reserved','unknown') OR x.updated_ms>NEW.created_ms))))
 OR NOT EXISTS(
 SELECT 1 FROM context_compaction_policy_current p JOIN context_revision r USING(owner_id,session_id)
 JOIN context_receipt z ON z.owner_id=r.owner_id AND z.session_id=r.session_id AND z.revision_no=r.revision_no
 WHERE p.owner_id=NEW.owner_id AND p.session_id=NEW.session_id AND p.revision_no=NEW.policy_revision
 AND r.revision_no=NEW.before_no AND r.revision_no=(SELECT max(q.revision_no) FROM context_revision q WHERE q.owner_id=r.owner_id AND q.session_id=r.session_id)
 AND p.provider_kind='local' AND p.mode<>'native' AND p.created_ms<=NEW.created_ms AND z.sealed_ms<=NEW.created_ms
 AND (p.capability_observed_ms IS NULL OR p.capability_observed_ms<=NEW.created_ms)
 AND (p.capability_expires_ms IS NULL OR p.capability_expires_ms>NEW.created_ms)
 AND r.model_hash=p.model_hash AND r.tokenizer_hash=p.tokenizer_hash AND r.template_tools_hash=p.template_tools_hash
 AND z.observation='measured' AND z.total_tokens>0
 AND (p.mode<>'absolute' OR p.threshold_value<=r.window_tokens-r.output_reserve-r.margin)
 AND (NEW.manual=1 OR (p.mode='absolute' AND z.total_tokens>=p.threshold_value) OR
 (p.mode='percent' AND z.total_tokens>=((r.window_tokens-r.output_reserve-r.margin)/100)*p.threshold_value+(((r.window_tokens-r.output_reserve-r.margin)%100)*p.threshold_value+99)/100))
 AND (SELECT count(*) FROM context_compaction_attempt x WHERE x.owner_id=p.owner_id AND x.session_id=p.session_id AND x.policy_revision=p.revision_no)<p.max_attempts
 AND NOT EXISTS(SELECT 1 FROM context_compaction_attempt x WHERE x.owner_id=p.owner_id AND x.session_id=p.session_id AND NEW.created_ms-x.updated_ms<p.cooldown_ms)
 AND NOT EXISTS(SELECT 1 FROM context_revision_item m JOIN context_item i USING(owner_id,session_id,item_id) WHERE m.owner_id=r.owner_id AND m.session_id=r.session_id AND m.revision_no=r.revision_no AND i.category='attachment' AND NOT EXISTS(SELECT 1 FROM context_attachment_current a WHERE a.owner_id=i.owner_id AND a.session_id=i.session_id AND a.item_id=i.item_id))
 )
BEGIN SELECT RAISE(ABORT,'compaction reservation unavailable'); END;
CREATE TRIGGER context_compaction_attempt_transition BEFORE UPDATE ON context_compaction_attempt
WHEN OLD.state NOT IN ('reserved','unknown') OR NEW.state='reserved' OR (OLD.state='unknown' AND NEW.state='unknown')
 OR NEW.owner_id<>OLD.owner_id OR NEW.session_id<>OLD.session_id OR NEW.attempt_id<>OLD.attempt_id OR NEW.policy_revision<>OLD.policy_revision OR NEW.before_no<>OLD.before_no OR NEW.manual<>OLD.manual OR NEW.created_ms<>OLD.created_ms OR NEW.deadline_ms<>OLD.deadline_ms OR NEW.updated_ms<OLD.updated_ms
 OR (NEW.state='unknown' AND NEW.updated_ms<OLD.deadline_ms)
 OR (NEW.state='failed' AND EXISTS(SELECT 1 FROM context_compaction c WHERE c.owner_id=OLD.owner_id AND c.idempotency_key=OLD.attempt_id))
 OR (NEW.state='succeeded' AND NOT EXISTS(
 SELECT 1 FROM context_compaction c JOIN context_compaction_policy p ON p.owner_id=c.owner_id AND p.session_id=c.session_id AND p.revision_no=OLD.policy_revision
 JOIN context_receipt b ON b.owner_id=c.owner_id AND b.session_id=c.session_id AND b.revision_no=c.before_no
 JOIN context_receipt a ON a.owner_id=c.owner_id AND a.session_id=c.session_id AND a.revision_no=c.after_no
 WHERE c.owner_id=OLD.owner_id AND c.session_id=OLD.session_id AND c.before_no=OLD.before_no AND c.after_no=NEW.after_no
 AND c.kind='compact' AND c.idempotency_key=OLD.attempt_id AND c.review_ref=NEW.evidence_ref AND c.recorded_ms>=OLD.created_ms AND c.recorded_ms<=NEW.updated_ms
 AND b.observation='measured' AND a.observation='measured'
 AND b.total_tokens-a.total_tokens >= (b.total_tokens/100)*p.min_reduction_percent+((b.total_tokens%100)*p.min_reduction_percent+99)/100))
BEGIN SELECT RAISE(ABORT,'compaction outcome unavailable'); END;
CREATE TRIGGER context_compaction_attempt_no_delete BEFORE DELETE ON context_compaction_attempt BEGIN SELECT RAISE(ABORT,'attempt retained'); END;
-- Once configured, every new compact must consume its exact reservation
-- before the deadline. The caller still supplies reviewed content/evidence.
-- A crash after commit leaves a reserved/unknown record for reconciliation.
CREATE TRIGGER context_compaction_reserved_guard BEFORE INSERT ON context_compaction
WHEN NEW.kind='compact' AND EXISTS(SELECT 1 FROM context_compaction_policy p WHERE p.owner_id=NEW.owner_id AND p.session_id=NEW.session_id)
 AND NOT EXISTS(
 SELECT 1 FROM context_compaction_attempt x JOIN context_compaction_policy_current p ON p.owner_id=x.owner_id AND p.session_id=x.session_id AND p.revision_no=x.policy_revision
 JOIN context_receipt b ON b.owner_id=x.owner_id AND b.session_id=x.session_id AND b.revision_no=x.before_no
 JOIN context_receipt a ON a.owner_id=x.owner_id AND a.session_id=x.session_id AND a.revision_no=NEW.after_no
 WHERE x.owner_id=NEW.owner_id AND x.session_id=NEW.session_id AND x.before_no=NEW.before_no AND x.attempt_id=NEW.idempotency_key
 AND x.state='reserved' AND x.created_ms<=NEW.recorded_ms AND x.deadline_ms>NEW.recorded_ms AND p.provider_kind='local'
 AND (p.capability_observed_ms IS NULL OR p.capability_observed_ms<=NEW.recorded_ms)
 AND (p.capability_expires_ms IS NULL OR p.capability_expires_ms>NEW.recorded_ms)
 AND b.observation='measured' AND a.observation='measured'
 AND b.total_tokens-a.total_tokens >= (b.total_tokens/100)*p.min_reduction_percent+((b.total_tokens%100)*p.min_reduction_percent+99)/100)
BEGIN SELECT RAISE(ABORT,'compaction requires exact reservation'); END;
