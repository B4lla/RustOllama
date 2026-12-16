-- Platform-specific identity binding with one canonical owner per instance.
-- Linux UID retains its original meaning. Windows uses the SID-derived
-- full OwnerId, not a truncated SID, synthetic UID or second account table.
CREATE TABLE local_windows_owner (
 singleton INTEGER PRIMARY KEY CHECK(singleton=1),
 owner_id TEXT NOT NULL CHECK(length(owner_id)=68 AND substr(owner_id,1,4)='win-' AND substr(owner_id,5) NOT GLOB '*[^0-9a-f]*')
) STRICT;
CREATE TRIGGER local_windows_owner_birth BEFORE INSERT ON local_windows_owner
WHEN EXISTS(SELECT 1 FROM local_windows_owner) OR EXISTS(SELECT 1 FROM local_owner)
 OR EXISTS(SELECT 1 FROM credential_authority WHERE owner_id<>NEW.owner_id)
 OR EXISTS(SELECT 1 FROM credential_registry WHERE owner_id<>NEW.owner_id)
 OR EXISTS(SELECT 1 FROM provider_account_epoch WHERE owner_id<>NEW.owner_id OR provider<>'claude' OR billing_kind<>'subscription' OR credential_ref IS NULL OR credential_ref NOT GLOB 'native-*')
BEGIN SELECT RAISE(ABORT,'Windows owner unavailable'); END;
CREATE TRIGGER local_windows_owner_no_update BEFORE UPDATE ON local_windows_owner
BEGIN SELECT RAISE(ABORT,'Windows owner retained'); END;
CREATE TRIGGER local_windows_owner_no_delete BEFORE DELETE ON local_windows_owner
BEGIN SELECT RAISE(ABORT,'Windows owner retained'); END;
CREATE TRIGGER local_owner_no_windows BEFORE INSERT ON local_owner
WHEN EXISTS(SELECT 1 FROM local_windows_owner)
BEGIN SELECT RAISE(ABORT,'Windows owner already bound'); END;
CREATE TRIGGER credential_registry_windows_owner BEFORE INSERT ON credential_registry
WHEN EXISTS(SELECT 1 FROM local_windows_owner WHERE owner_id<>NEW.owner_id)
BEGIN SELECT RAISE(ABORT,'wrong Windows owner'); END;
CREATE TRIGGER credential_authority_windows_owner BEFORE INSERT ON credential_authority
WHEN EXISTS(SELECT 1 FROM local_windows_owner WHERE owner_id<>NEW.owner_id)
BEGIN SELECT RAISE(ABORT,'wrong Windows owner'); END;
-- Reuse the canonical epoch table and its revocation/uniqueness constraints.
-- Windows admission is deliberately account metadata only; no scope/session
-- authority is added to the Linux UID-based session or remote job APIs.
DROP TRIGGER provider_account_birth;
CREATE TRIGGER provider_account_birth BEFORE INSERT ON provider_account_epoch
WHEN NEW.revoked_ms IS NOT NULL OR (NOT EXISTS(SELECT 1 FROM local_owner WHERE owner_id=NEW.owner_id) AND NOT EXISTS(SELECT 1 FROM local_windows_owner WHERE owner_id=NEW.owner_id AND NEW.provider='claude' AND NEW.billing_kind='subscription' AND NEW.credential_ref GLOB 'native-*'))
 OR NEW.epoch<>coalesce((SELECT max(epoch) FROM provider_account_epoch WHERE owner_id=NEW.owner_id AND account_id=NEW.account_id),0)+1
 OR EXISTS(SELECT 1 FROM provider_account_epoch a WHERE a.owner_id=NEW.owner_id AND a.account_id=NEW.account_id AND (a.revoked_ms IS NULL OR a.revoked_ms>NEW.bound_ms))
BEGIN SELECT RAISE(ABORT,'provider account unavailable'); END;

