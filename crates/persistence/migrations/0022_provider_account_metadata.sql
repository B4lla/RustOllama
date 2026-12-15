-- F12/F13/F14: account epochs, capability observations and external session
-- bindings; credential_ref is opaque vault metadata, not a credential.
-- No login, API traffic, provider history ingestion, spend or automatic routing.
CREATE TABLE provider_account_epoch (
 owner_id TEXT NOT NULL, account_id TEXT NOT NULL CHECK(length(account_id) BETWEEN 1 AND 128 AND account_id NOT GLOB '*[^a-zA-Z0-9_-]*'), epoch INTEGER NOT NULL CHECK(epoch>0),
 provider TEXT NOT NULL CHECK(provider IN ('codex','claude','local','other')),
 billing_kind TEXT NOT NULL CHECK(billing_kind IN ('subscription','local','api')),
 credential_ref TEXT CHECK(credential_ref IS NULL OR (length(credential_ref) BETWEEN 1 AND 128 AND credential_ref NOT GLOB '*[^a-zA-Z0-9_-]*')),
 bound_ms INTEGER NOT NULL CHECK(bound_ms>=0), revoked_ms INTEGER CHECK(revoked_ms>=bound_ms),
 PRIMARY KEY(owner_id,account_id,epoch),
 CHECK((provider='local' AND billing_kind='local' AND credential_ref IS NULL) OR (provider<>'local' AND billing_kind<>'local' AND credential_ref IS NOT NULL))
) STRICT;
CREATE UNIQUE INDEX provider_account_live ON provider_account_epoch(owner_id,account_id) WHERE revoked_ms IS NULL;
CREATE TABLE provider_capability_revision (
 owner_id TEXT NOT NULL, account_id TEXT NOT NULL, epoch INTEGER NOT NULL, revision_no INTEGER NOT NULL CHECK(revision_no>0),
 adapter_version TEXT NOT NULL CHECK(length(adapter_version) BETWEEN 1 AND 128 AND adapter_version NOT GLOB '*[^a-zA-Z0-9_-]*'), capability_hash BLOB NOT NULL CHECK(length(capability_hash)=32), observed_ms INTEGER NOT NULL CHECK(observed_ms>=0), expires_ms INTEGER CHECK(expires_ms>observed_ms),
 PRIMARY KEY(owner_id,account_id,epoch,revision_no),
 FOREIGN KEY(owner_id,account_id,epoch) REFERENCES provider_account_epoch(owner_id,account_id,epoch)
) STRICT;
CREATE TABLE provider_session_binding (
 owner_id TEXT NOT NULL, session_id TEXT NOT NULL, account_id TEXT NOT NULL, epoch INTEGER NOT NULL,
 thread_ref TEXT NOT NULL CHECK(length(thread_ref) BETWEEN 1 AND 128 AND thread_ref NOT GLOB '*[^a-zA-Z0-9_-]*'), capability_revision INTEGER NOT NULL, created_ms INTEGER NOT NULL CHECK(created_ms>=0),
 PRIMARY KEY(owner_id,session_id), UNIQUE(owner_id,account_id,epoch,thread_ref),
 FOREIGN KEY(owner_id,session_id) REFERENCES conversation_session(owner_id,session_id),
 FOREIGN KEY(owner_id,account_id,epoch,capability_revision) REFERENCES provider_capability_revision(owner_id,account_id,epoch,revision_no)
) STRICT;
CREATE TABLE provider_turn_binding (
 owner_id TEXT NOT NULL, run_id TEXT NOT NULL, session_id TEXT NOT NULL, turn_ref TEXT NOT NULL CHECK(length(turn_ref) BETWEEN 1 AND 128 AND turn_ref NOT GLOB '*[^a-zA-Z0-9_-]*'), created_ms INTEGER NOT NULL CHECK(created_ms>=0),
 PRIMARY KEY(owner_id,run_id), UNIQUE(owner_id,session_id,turn_ref),
 FOREIGN KEY(owner_id,run_id) REFERENCES run_session(owner_id,run_id),
 FOREIGN KEY(owner_id,session_id) REFERENCES provider_session_binding(owner_id,session_id)
) STRICT;
CREATE TABLE provider_usage_receipt (
 owner_id TEXT NOT NULL, run_id TEXT NOT NULL, seq INTEGER NOT NULL CHECK(seq>0),
 metric TEXT NOT NULL CHECK(metric IN ('input_tokens','output_tokens','cached_tokens','context_tokens','billed_tokens')),
 value INTEGER CHECK(value>=0), observation TEXT NOT NULL CHECK(observation IN ('measured','estimated','unknown')),
 evidence_ref TEXT NOT NULL CHECK(length(evidence_ref) BETWEEN 1 AND 128 AND evidence_ref NOT GLOB '*[^a-zA-Z0-9_-]*'), recorded_ms INTEGER NOT NULL CHECK(recorded_ms>=0),
 PRIMARY KEY(owner_id,run_id,seq),
 FOREIGN KEY(owner_id,run_id) REFERENCES provider_turn_binding(owner_id,run_id),
 CHECK((value IS NULL)=(observation='unknown'))
) STRICT;
CREATE TRIGGER provider_account_birth BEFORE INSERT ON provider_account_epoch
WHEN NEW.revoked_ms IS NOT NULL OR NOT EXISTS(SELECT 1 FROM local_owner WHERE owner_id=NEW.owner_id)
 OR NEW.epoch<>coalesce((SELECT max(epoch) FROM provider_account_epoch WHERE owner_id=NEW.owner_id AND account_id=NEW.account_id),0)+1
 OR EXISTS(SELECT 1 FROM provider_account_epoch a WHERE a.owner_id=NEW.owner_id AND a.account_id=NEW.account_id AND (a.revoked_ms IS NULL OR a.revoked_ms>NEW.bound_ms))
BEGIN SELECT RAISE(ABORT,'provider account unavailable'); END;
CREATE TRIGGER provider_account_revoke BEFORE UPDATE ON provider_account_epoch
WHEN OLD.revoked_ms IS NOT NULL OR NEW.revoked_ms IS NULL OR NEW.owner_id<>OLD.owner_id OR NEW.account_id<>OLD.account_id OR NEW.epoch<>OLD.epoch OR NEW.provider<>OLD.provider OR NEW.billing_kind<>OLD.billing_kind OR NEW.credential_ref IS NOT OLD.credential_ref OR NEW.bound_ms<>OLD.bound_ms
 OR EXISTS(SELECT 1 FROM provider_capability_revision c WHERE c.owner_id=OLD.owner_id AND c.account_id=OLD.account_id AND c.epoch=OLD.epoch AND c.observed_ms>NEW.revoked_ms)
 OR EXISTS(SELECT 1 FROM provider_session_binding s WHERE s.owner_id=OLD.owner_id AND s.account_id=OLD.account_id AND s.epoch=OLD.epoch AND s.created_ms>NEW.revoked_ms)
 OR EXISTS(SELECT 1 FROM provider_turn_binding t JOIN provider_session_binding s USING(owner_id,session_id) WHERE s.owner_id=OLD.owner_id AND s.account_id=OLD.account_id AND s.epoch=OLD.epoch AND t.created_ms>NEW.revoked_ms)
BEGIN SELECT RAISE(ABORT,'provider revocation unavailable'); END;
CREATE TRIGGER provider_account_no_delete BEFORE DELETE ON provider_account_epoch BEGIN SELECT RAISE(ABORT,'provider identity retained'); END;
CREATE TRIGGER provider_capability_birth BEFORE INSERT ON provider_capability_revision
WHEN NEW.revision_no<>coalesce((SELECT max(revision_no) FROM provider_capability_revision WHERE owner_id=NEW.owner_id AND account_id=NEW.account_id AND epoch=NEW.epoch),0)+1
 OR NOT EXISTS(SELECT 1 FROM provider_account_epoch a WHERE a.owner_id=NEW.owner_id AND a.account_id=NEW.account_id AND a.epoch=NEW.epoch AND a.revoked_ms IS NULL AND a.bound_ms<=NEW.observed_ms)
 OR EXISTS(SELECT 1 FROM provider_capability_revision p WHERE p.owner_id=NEW.owner_id AND p.account_id=NEW.account_id AND p.epoch=NEW.epoch AND p.revision_no=NEW.revision_no-1 AND p.observed_ms>NEW.observed_ms)
BEGIN SELECT RAISE(ABORT,'capability observation unavailable'); END;
CREATE TRIGGER provider_session_birth BEFORE INSERT ON provider_session_binding
WHEN EXISTS(SELECT 1 FROM provider_session_binding WHERE owner_id=NEW.owner_id AND account_id=NEW.account_id AND epoch=NEW.epoch AND thread_ref=NEW.thread_ref)
 OR NOT EXISTS(SELECT 1 FROM owner_preference_scope s JOIN conversation_session cs ON cs.owner_id=s.owner_id AND cs.session_id=s.id WHERE s.owner_id=NEW.owner_id AND s.kind=3 AND s.id=NEW.session_id AND s.live=1 AND cs.created_ms<=NEW.created_ms)
 OR NOT EXISTS(SELECT 1 FROM provider_capability_revision c JOIN provider_account_epoch a USING(owner_id,account_id,epoch)
 WHERE c.owner_id=NEW.owner_id AND c.account_id=NEW.account_id AND c.epoch=NEW.epoch AND c.revision_no=NEW.capability_revision AND a.revoked_ms IS NULL AND a.billing_kind<>'api' AND c.observed_ms<=NEW.created_ms AND (c.expires_ms IS NULL OR NEW.created_ms<c.expires_ms)
 AND c.revision_no=(SELECT max(p.revision_no) FROM provider_capability_revision p WHERE p.owner_id=c.owner_id AND p.account_id=c.account_id AND p.epoch=c.epoch))
BEGIN SELECT RAISE(ABORT,'provider session unavailable'); END;
CREATE TRIGGER provider_turn_birth BEFORE INSERT ON provider_turn_binding
WHEN EXISTS(SELECT 1 FROM provider_turn_binding WHERE owner_id=NEW.owner_id AND session_id=NEW.session_id AND turn_ref=NEW.turn_ref)
 OR NOT EXISTS(SELECT 1 FROM run_session b JOIN run r USING(owner_id,run_id) JOIN provider_session_binding p ON p.owner_id=b.owner_id AND p.session_id=b.session_id
 JOIN provider_account_epoch a ON a.owner_id=p.owner_id AND a.account_id=p.account_id AND a.epoch=p.epoch
 JOIN owner_preference_scope s ON s.owner_id=p.owner_id AND s.kind=3 AND s.id=p.session_id
 WHERE b.owner_id=NEW.owner_id AND b.run_id=NEW.run_id AND b.session_id=NEW.session_id AND r.created_ms<=NEW.created_ms AND p.created_ms<=NEW.created_ms AND s.live=1 AND a.revoked_ms IS NULL AND a.billing_kind<>'api' AND r.state NOT IN ('completed','failed','cancelled','interrupted')
 AND EXISTS(SELECT 1 FROM provider_capability_revision c WHERE c.owner_id=p.owner_id AND c.account_id=p.account_id AND c.epoch=p.epoch AND c.revision_no=(SELECT max(x.revision_no) FROM provider_capability_revision x WHERE x.owner_id=c.owner_id AND x.account_id=c.account_id AND x.epoch=c.epoch) AND c.observed_ms<=NEW.created_ms AND (c.expires_ms IS NULL OR NEW.created_ms<c.expires_ms)))
BEGIN SELECT RAISE(ABORT,'provider turn unavailable'); END;
CREATE TRIGGER provider_usage_birth BEFORE INSERT ON provider_usage_receipt
WHEN NEW.seq<>coalesce((SELECT max(seq) FROM provider_usage_receipt WHERE owner_id=NEW.owner_id AND run_id=NEW.run_id),0)+1
 OR NOT EXISTS(SELECT 1 FROM provider_turn_binding t WHERE t.owner_id=NEW.owner_id AND t.run_id=NEW.run_id AND t.created_ms<=NEW.recorded_ms)
 OR EXISTS(SELECT 1 FROM provider_usage_receipt p WHERE p.owner_id=NEW.owner_id AND p.run_id=NEW.run_id AND p.seq=NEW.seq-1 AND p.recorded_ms>NEW.recorded_ms)
BEGIN SELECT RAISE(ABORT,'usage observation unavailable'); END;
CREATE TRIGGER provider_capability_revision_duplicate BEFORE INSERT ON provider_capability_revision WHEN EXISTS(SELECT 1 FROM provider_capability_revision t WHERE t.owner_id=NEW.owner_id AND t.account_id=NEW.account_id AND t.epoch=NEW.epoch AND t.revision_no=NEW.revision_no) BEGIN SELECT RAISE(ABORT,'identity retained'); END;
CREATE TRIGGER provider_capability_revision_no_update BEFORE UPDATE ON provider_capability_revision BEGIN SELECT RAISE(ABORT,'record immutable'); END;
CREATE TRIGGER provider_capability_revision_no_delete BEFORE DELETE ON provider_capability_revision BEGIN SELECT RAISE(ABORT,'record retained'); END;
CREATE TRIGGER provider_session_binding_duplicate BEFORE INSERT ON provider_session_binding WHEN EXISTS(SELECT 1 FROM provider_session_binding t WHERE t.owner_id=NEW.owner_id AND t.session_id=NEW.session_id) BEGIN SELECT RAISE(ABORT,'identity retained'); END;
CREATE TRIGGER provider_session_binding_no_update BEFORE UPDATE ON provider_session_binding BEGIN SELECT RAISE(ABORT,'record immutable'); END;
CREATE TRIGGER provider_session_binding_no_delete BEFORE DELETE ON provider_session_binding BEGIN SELECT RAISE(ABORT,'record retained'); END;
CREATE TRIGGER provider_turn_binding_duplicate BEFORE INSERT ON provider_turn_binding WHEN EXISTS(SELECT 1 FROM provider_turn_binding t WHERE t.owner_id=NEW.owner_id AND t.run_id=NEW.run_id) BEGIN SELECT RAISE(ABORT,'identity retained'); END;
CREATE TRIGGER provider_turn_binding_no_update BEFORE UPDATE ON provider_turn_binding BEGIN SELECT RAISE(ABORT,'record immutable'); END;
CREATE TRIGGER provider_turn_binding_no_delete BEFORE DELETE ON provider_turn_binding BEGIN SELECT RAISE(ABORT,'record retained'); END;
CREATE TRIGGER provider_usage_receipt_duplicate BEFORE INSERT ON provider_usage_receipt WHEN EXISTS(SELECT 1 FROM provider_usage_receipt t WHERE t.owner_id=NEW.owner_id AND t.run_id=NEW.run_id AND t.seq=NEW.seq) BEGIN SELECT RAISE(ABORT,'identity retained'); END;
CREATE TRIGGER provider_usage_receipt_no_update BEFORE UPDATE ON provider_usage_receipt BEGIN SELECT RAISE(ABORT,'record immutable'); END;
CREATE TRIGGER provider_usage_receipt_no_delete BEFORE DELETE ON provider_usage_receipt BEGIN SELECT RAISE(ABORT,'record retained'); END;
