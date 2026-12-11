-- F12a/F19e: local OS custody and anchored authority checkpoints.
-- Migration 0040 remains the structural remote-job policy layer, not a second vault.
-- Only typed opaque registry metadata; never secret material.
CREATE TABLE credential_registry (
    owner_id TEXT PRIMARY KEY NOT NULL CHECK(length(owner_id) BETWEEN 1 AND 128),
    revision INTEGER NOT NULL CHECK(revision >= 0),
    snapshot TEXT NOT NULL CHECK(length(CAST(snapshot AS BLOB)) BETWEEN 1 AND 4194304)
) STRICT;

CREATE TRIGGER credential_registry_revision
BEFORE UPDATE ON credential_registry
WHEN NEW.owner_id <> OLD.owner_id OR NEW.revision <> OLD.revision + 1
BEGIN
    SELECT RAISE(ABORT, 'invalid credential registry transition');
END;

CREATE TRIGGER credential_registry_no_delete
BEFORE DELETE ON credential_registry
BEGIN
    SELECT RAISE(ABORT, 'credential registry tombstones must be retained');
END;

-- Principal-wide authority; do not partition global native holds by account.
CREATE TABLE credential_authority (
    singleton INTEGER PRIMARY KEY NOT NULL CHECK(singleton = 1),
    owner_id TEXT NOT NULL CHECK(length(owner_id) BETWEEN 1 AND 128),
    revision INTEGER NOT NULL CHECK(revision >= 0),
    snapshot TEXT NOT NULL CHECK(length(CAST(snapshot AS BLOB)) BETWEEN 1 AND 8388608)
) STRICT;

CREATE TRIGGER credential_authority_revision
BEFORE UPDATE ON credential_authority
WHEN NEW.singleton <> OLD.singleton OR NEW.owner_id <> OLD.owner_id OR NEW.revision <> OLD.revision + 1
BEGIN
    SELECT RAISE(ABORT, 'invalid credential authority transition');
END;

CREATE TRIGGER credential_authority_no_delete
BEFORE DELETE ON credential_authority
BEGIN
    SELECT RAISE(ABORT, 'credential authority tombstones must be retained');
END;

-- Prevent INSERT OR REPLACE from resetting a checkpoint even when
-- recursive_triggers is OFF. Only the initial revision may be inserted.
CREATE TRIGGER credential_registry_birth
BEFORE INSERT ON credential_registry
WHEN NEW.revision <> 0 OR EXISTS (SELECT 1 FROM credential_registry)
     OR EXISTS (SELECT 1 FROM local_owner WHERE owner_id <> NEW.owner_id)
BEGIN
    SELECT RAISE(ABORT, 'credential registry already initialized or wrong owner');
END;

CREATE TRIGGER credential_authority_birth
BEFORE INSERT ON credential_authority
WHEN NEW.revision <> 0 OR EXISTS (SELECT 1 FROM credential_authority)
     OR NOT EXISTS (SELECT 1 FROM credential_registry WHERE owner_id = NEW.owner_id)
     OR EXISTS (SELECT 1 FROM local_owner WHERE owner_id <> NEW.owner_id)
BEGIN
    SELECT RAISE(ABORT, 'credential authority already initialized or wrong owner');
END;
