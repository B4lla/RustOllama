-- Integration candidate, NOT a numbered or automatically applied migration.
-- Merge into the single F01 migration sequence and backup/restore inventory.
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
