-- Remote transfer identity and explicit terminal observations.
-- Partial bytes remain outside SQLite and are never trusted before final hash.
CREATE TABLE cas_remote_transfer(
    scope TEXT NOT NULL REFERENCES cas_catalog(scope),
    id TEXT NOT NULL CHECK(length(id)=64 AND id NOT GLOB '*[^0-9a-f]*'),
    plan_sha256 TEXT NOT NULL CHECK(length(plan_sha256)=64 AND plan_sha256 NOT GLOB '*[^0-9a-f]*'),
    activation_sha256 TEXT NOT NULL CHECK(length(activation_sha256)=64 AND activation_sha256 NOT GLOB '*[^0-9a-f]*'),
    record_json TEXT NOT NULL CHECK(length(CAST(record_json AS BLOB)) BETWEEN 1 AND 16384 AND json_valid(record_json)),
    record_sha256 TEXT NOT NULL CHECK(length(record_sha256)=64 AND record_sha256 NOT GLOB '*[^0-9a-f]*'),
    created_ms INTEGER NOT NULL CHECK(created_ms>=0),
    updated_ms INTEGER NOT NULL CHECK(updated_ms>=created_ms),
    phase TEXT NOT NULL CHECK(phase IN ('active','published','abandoned')),
    manifest_id TEXT CHECK(length(manifest_id)=64 AND manifest_id NOT GLOB '*[^0-9a-f]*'),
    CHECK((phase='published' AND manifest_id IS NOT NULL) OR (phase<>'published' AND manifest_id IS NULL)),
    PRIMARY KEY(scope,id)
) STRICT, WITHOUT ROWID;
CREATE TRIGGER cas_remote_transfer_insert BEFORE INSERT ON cas_remote_transfer
WHEN NEW.phase<>'active' OR NEW.created_ms<>NEW.updated_ms
 OR EXISTS(SELECT 1 FROM cas_remote_transfer WHERE scope=NEW.scope AND id=NEW.id)
 OR NOT EXISTS(SELECT 1 FROM cas_catalog WHERE scope=NEW.scope AND activation_sha256=NEW.activation_sha256)
BEGIN SELECT RAISE(ABORT,'invalid transfer identity'); END;
CREATE TRIGGER cas_remote_transfer_no_delete BEFORE DELETE ON cas_remote_transfer
BEGIN SELECT RAISE(ABORT,'transfer history retained'); END;
CREATE TRIGGER cas_remote_transfer_transition BEFORE UPDATE ON cas_remote_transfer
WHEN OLD.phase<>'active' OR NEW.phase NOT IN ('published','abandoned')
 OR NEW.scope<>OLD.scope OR NEW.id<>OLD.id OR NEW.plan_sha256<>OLD.plan_sha256
 OR NEW.activation_sha256<>OLD.activation_sha256 OR NEW.record_json<>OLD.record_json
 OR NEW.record_sha256<>OLD.record_sha256 OR NEW.created_ms<>OLD.created_ms OR NEW.updated_ms<OLD.updated_ms
 OR (NEW.phase='published' AND NOT EXISTS(
     SELECT 1 FROM cas_ref m JOIN cas_ref w ON w.scope=m.scope AND w.namespace='model' AND w.id=NEW.manifest_id
     WHERE m.scope=NEW.scope AND m.namespace='artifact' AND m.id='manifest-'||NEW.manifest_id
       AND m.sha256=NEW.manifest_id AND m.retired_ms IS NULL AND w.retired_ms IS NULL))
BEGIN SELECT RAISE(ABORT,'invalid transfer transition'); END;
PRAGMA user_version=8;
