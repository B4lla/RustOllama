-- User selection metadata only. Never a login, capability, provider thread
-- or run binding. Append-only revisions, including explicit clear events.
CREATE TABLE provider_selection_revision (
 owner_id TEXT NOT NULL, session_id TEXT NOT NULL,
 revision INTEGER NOT NULL CHECK(revision>0),
 account_id TEXT, account_epoch INTEGER,
 recorded_ms INTEGER NOT NULL CHECK(recorded_ms>=0),
 PRIMARY KEY(owner_id,session_id,revision),
 FOREIGN KEY(owner_id,session_id) REFERENCES conversation_session(owner_id,session_id),
 FOREIGN KEY(owner_id,account_id,account_epoch) REFERENCES provider_account_epoch(owner_id,account_id,epoch),
 CHECK((account_id IS NULL AND account_epoch IS NULL) OR (account_id IS NOT NULL AND account_epoch IS NOT NULL AND account_epoch>0))
) STRICT;
CREATE TRIGGER provider_selection_birth BEFORE INSERT ON provider_selection_revision
WHEN NOT EXISTS(SELECT 1 FROM local_windows_owner WHERE owner_id=NEW.owner_id)
 OR NEW.revision<>coalesce((SELECT max(revision) FROM provider_selection_revision WHERE owner_id=NEW.owner_id AND session_id=NEW.session_id),0)+1
 OR EXISTS(SELECT 1 FROM provider_selection_revision WHERE owner_id=NEW.owner_id AND session_id=NEW.session_id AND recorded_ms>NEW.recorded_ms)
 OR NOT EXISTS(SELECT 1 FROM conversation_session s JOIN conversation c USING(owner_id,conversation_id)
 JOIN conversation_project b USING(owner_id,conversation_id)
 JOIN owner_project p USING(owner_id,project_id)
 JOIN owner_workspace w USING(owner_id,workspace_id)
 WHERE s.owner_id=NEW.owner_id AND s.session_id=NEW.session_id AND s.closed_ms IS NULL AND c.deleted_ms IS NULL AND p.retired=0 AND w.retired=0 AND s.created_ms<=NEW.recorded_ms)
 OR EXISTS(SELECT 1 FROM provider_session_binding WHERE owner_id=NEW.owner_id AND session_id=NEW.session_id)
 OR (NEW.account_id IS NOT NULL AND NOT EXISTS(SELECT 1 FROM provider_account_epoch a WHERE a.owner_id=NEW.owner_id AND a.account_id=NEW.account_id AND a.epoch=NEW.account_epoch AND a.provider='claude' AND a.billing_kind='subscription' AND a.credential_ref GLOB 'native-*' AND a.revoked_ms IS NULL AND a.bound_ms<=NEW.recorded_ms AND a.epoch=(SELECT max(epoch) FROM provider_account_epoch WHERE owner_id=a.owner_id AND account_id=a.account_id)))
BEGIN SELECT RAISE(ABORT,'provider selection unavailable'); END;
CREATE TRIGGER provider_selection_no_update BEFORE UPDATE ON provider_selection_revision
BEGIN SELECT RAISE(ABORT,'provider selection retained'); END;
CREATE TRIGGER provider_selection_no_delete BEFORE DELETE ON provider_selection_revision
BEGIN SELECT RAISE(ABORT,'provider selection retained'); END;
