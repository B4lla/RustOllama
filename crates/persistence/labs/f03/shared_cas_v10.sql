-- Explicit, immutable exact-scope snapshots. No automatic release.
CREATE TABLE cas_snapshot(
    scope TEXT NOT NULL CHECK(length(scope) BETWEEN 1 AND 1024 AND json_valid(scope)),
    id TEXT NOT NULL CHECK(length(id)=64 AND id NOT GLOB '*[^0-9a-f]*'),
    record_json TEXT NOT NULL CHECK(length(CAST(record_json AS BLOB)) BETWEEN 1 AND 262144 AND json_valid(record_json)),
    created_ms INTEGER NOT NULL CHECK(created_ms>=0),
    released_ms INTEGER CHECK(released_ms>=created_ms),
    PRIMARY KEY(scope,id)
) STRICT, WITHOUT ROWID;
CREATE TABLE cas_snapshot_member(
    scope TEXT NOT NULL,snapshot_id TEXT NOT NULL,namespace TEXT NOT NULL,ref_id TEXT NOT NULL,
    sha256 TEXT NOT NULL REFERENCES cas_blob(sha256),
    PRIMARY KEY(scope,snapshot_id,namespace,ref_id),
    FOREIGN KEY(scope,snapshot_id) REFERENCES cas_snapshot(scope,id),
    FOREIGN KEY(scope,namespace,ref_id) REFERENCES cas_ref(scope,namespace,id)
) STRICT, WITHOUT ROWID;
CREATE INDEX cas_snapshot_member_ref ON cas_snapshot_member(scope,namespace,ref_id);
CREATE TRIGGER cas_snapshot_insert BEFORE INSERT ON cas_snapshot
WHEN NEW.released_ms IS NOT NULL OR EXISTS(SELECT 1 FROM cas_snapshot WHERE scope=NEW.scope AND id=NEW.id)
BEGIN SELECT RAISE(ABORT,'invalid snapshot identity'); END;
CREATE TRIGGER cas_snapshot_transition BEFORE UPDATE ON cas_snapshot
WHEN NEW.scope<>OLD.scope OR NEW.id<>OLD.id OR NEW.record_json<>OLD.record_json OR NEW.created_ms<>OLD.created_ms
 OR OLD.released_ms IS NOT NULL OR NEW.released_ms IS NULL
BEGIN SELECT RAISE(ABORT,'invalid snapshot release'); END;
CREATE TRIGGER cas_snapshot_no_delete BEFORE DELETE ON cas_snapshot
BEGIN SELECT RAISE(ABORT,'snapshot history retained'); END;
CREATE TRIGGER cas_snapshot_member_insert BEFORE INSERT ON cas_snapshot_member
WHEN EXISTS(SELECT 1 FROM cas_snapshot_member WHERE scope=NEW.scope AND snapshot_id=NEW.snapshot_id AND namespace=NEW.namespace AND ref_id=NEW.ref_id)
 OR NOT EXISTS(SELECT 1 FROM cas_snapshot s JOIN cas_ref r ON r.scope=s.scope WHERE s.scope=NEW.scope AND s.id=NEW.snapshot_id
    AND s.released_ms IS NULL AND r.namespace=NEW.namespace AND r.id=NEW.ref_id AND r.sha256=NEW.sha256
    AND r.retired_ms IS NULL AND r.created_ms<=s.created_ms)
BEGIN SELECT RAISE(ABORT,'invalid snapshot member'); END;
CREATE TRIGGER cas_snapshot_member_no_update BEFORE UPDATE ON cas_snapshot_member
BEGIN SELECT RAISE(ABORT,'immutable snapshot member'); END;
CREATE TRIGGER cas_snapshot_member_no_delete BEFORE DELETE ON cas_snapshot_member
BEGIN SELECT RAISE(ABORT,'snapshot membership retained'); END;
CREATE TRIGGER cas_snapshot_protect_ref BEFORE UPDATE OF retired_ms ON cas_ref
WHEN EXISTS(SELECT 1 FROM cas_snapshot_member m JOIN cas_snapshot s ON s.scope=m.scope AND s.id=m.snapshot_id
 WHERE m.scope=OLD.scope AND m.namespace=OLD.namespace AND m.ref_id=OLD.id
   AND (s.released_ms IS NULL OR s.released_ms>NEW.retired_ms))
BEGIN SELECT RAISE(ABORT,'snapshot protects reference'); END;
PRAGMA user_version=10;
