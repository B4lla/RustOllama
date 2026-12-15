-- F01 integration candidate: Windows local principal, mutually exclusive
-- with the legacy Linux UID binding. Apply only as part of F01's ordered
-- migration sequence after 0044; never manually apply from the daemon.
-- owner_id is win- + SHA256(domain || verified SID). No raw SID or UID alias.
CREATE TABLE local_owner_windows (
 singleton INTEGER PRIMARY KEY CHECK(singleton=1),
 owner_id TEXT NOT NULL CHECK(length(owner_id)=68 AND substr(owner_id,1,4)='win-'
   AND substr(owner_id,5) NOT GLOB '*[^0-9a-f]*')
) STRICT;
CREATE TRIGGER windows_owner_birth BEFORE INSERT ON local_owner_windows
WHEN EXISTS(SELECT 1 FROM local_owner_windows) OR EXISTS(SELECT 1 FROM local_owner)
 OR EXISTS(SELECT 1 FROM run) OR EXISTS(SELECT 1 FROM conversation)
 OR EXISTS(SELECT 1 FROM owner_project) OR EXISTS(SELECT 1 FROM credential_registry)
 OR EXISTS(SELECT 1 FROM credential_authority)
BEGIN SELECT RAISE(ABORT,'Windows owner binding unavailable'); END;
CREATE TRIGGER windows_owner_no_update BEFORE UPDATE ON local_owner_windows
BEGIN SELECT RAISE(ABORT,'Windows owner binding immutable'); END;
CREATE TRIGGER windows_owner_no_delete BEFORE DELETE ON local_owner_windows
BEGIN SELECT RAISE(ABORT,'Windows owner binding retained'); END;
CREATE TRIGGER linux_owner_excludes_windows BEFORE INSERT ON local_owner
WHEN EXISTS(SELECT 1 FROM local_owner_windows)
BEGIN SELECT RAISE(ABORT,'Windows owner already bound'); END;
CREATE TRIGGER windows_credential_registry_owner BEFORE INSERT ON credential_registry
WHEN EXISTS(SELECT 1 FROM local_owner_windows WHERE owner_id<>NEW.owner_id)
BEGIN SELECT RAISE(ABORT,'wrong Windows owner'); END;
CREATE TRIGGER windows_credential_authority_owner BEFORE INSERT ON credential_authority
WHEN EXISTS(SELECT 1 FROM local_owner_windows WHERE owner_id<>NEW.owner_id)
BEGIN SELECT RAISE(ABORT,'wrong Windows owner'); END;
