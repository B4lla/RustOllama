-- Dedicated F03 lab, never apply to product DB.
PRAGMA application_id=1380143937;
PRAGMA user_version=1;
CREATE TABLE cas_blob(
    sha256 TEXT PRIMARY KEY CHECK(length(sha256)=64 AND sha256 NOT GLOB '*[^0-9a-f]*'),
    bytes INTEGER NOT NULL CHECK(bytes>=0),
    registered_ms INTEGER NOT NULL CHECK(registered_ms>=0)
) STRICT, WITHOUT ROWID;
CREATE TABLE cas_ref(
    scope TEXT NOT NULL CHECK(length(scope) BETWEEN 1 AND 1024 AND json_valid(scope)),
    namespace TEXT NOT NULL CHECK(namespace IN ('model','attachment','revision','artifact')),
    id TEXT NOT NULL CHECK(length(id) BETWEEN 1 AND 128 AND id NOT GLOB '*[^a-zA-Z0-9_-]*'),
    sha256 TEXT NOT NULL REFERENCES cas_blob(sha256),
    created_ms INTEGER NOT NULL CHECK(created_ms>=0),
    retired_ms INTEGER CHECK(retired_ms>=created_ms),
    PRIMARY KEY(scope,namespace,id)
) STRICT, WITHOUT ROWID;
CREATE TABLE cas_lease(
    scope TEXT NOT NULL,namespace TEXT NOT NULL,ref_id TEXT NOT NULL,
    id TEXT NOT NULL CHECK(length(id) BETWEEN 1 AND 128 AND id NOT GLOB '*[^a-zA-Z0-9_-]*'),
    acquired_ms INTEGER NOT NULL CHECK(acquired_ms>=0),
    released_ms INTEGER CHECK(released_ms>=acquired_ms),
    PRIMARY KEY(scope,namespace,ref_id,id),
    FOREIGN KEY(scope,namespace,ref_id) REFERENCES cas_ref(scope,namespace,id)
) STRICT, WITHOUT ROWID;
CREATE INDEX cas_ref_blob ON cas_ref(sha256);
CREATE TRIGGER cas_blob_no_update BEFORE UPDATE ON cas_blob BEGIN SELECT RAISE(ABORT,'immutable blob'); END;
CREATE TRIGGER cas_blob_no_delete BEFORE DELETE ON cas_blob BEGIN SELECT RAISE(ABORT,'blob retained'); END;
CREATE TRIGGER cas_ref_no_delete BEFORE DELETE ON cas_ref BEGIN SELECT RAISE(ABORT,'reference tombstone retained'); END;
CREATE TRIGGER cas_ref_retire BEFORE UPDATE ON cas_ref
WHEN NEW.scope<>OLD.scope OR NEW.namespace<>OLD.namespace OR NEW.id<>OLD.id OR NEW.sha256<>OLD.sha256
 OR NEW.created_ms<>OLD.created_ms OR OLD.retired_ms IS NOT NULL OR NEW.retired_ms IS NULL
 OR EXISTS(SELECT 1 FROM cas_lease l WHERE l.scope=OLD.scope AND l.namespace=OLD.namespace AND l.ref_id=OLD.id
           AND (l.released_ms IS NULL OR l.released_ms>NEW.retired_ms))
BEGIN SELECT RAISE(ABORT,'invalid retirement'); END;
CREATE TRIGGER cas_ref_insert BEFORE INSERT ON cas_ref WHEN NEW.retired_ms IS NOT NULL
BEGIN SELECT RAISE(ABORT,'new reference must be live'); END;
CREATE TRIGGER cas_lease_insert BEFORE INSERT ON cas_lease
WHEN NEW.released_ms IS NOT NULL OR NOT EXISTS(
 SELECT 1 FROM cas_ref r WHERE r.scope=NEW.scope AND r.namespace=NEW.namespace AND r.id=NEW.ref_id
 AND r.retired_ms IS NULL AND NEW.acquired_ms>=r.created_ms)
BEGIN SELECT RAISE(ABORT,'invalid lease'); END;
CREATE TRIGGER cas_lease_no_delete BEFORE DELETE ON cas_lease BEGIN SELECT RAISE(ABORT,'lease tombstone retained'); END;
CREATE TRIGGER cas_lease_release BEFORE UPDATE ON cas_lease
WHEN NEW.scope<>OLD.scope OR NEW.namespace<>OLD.namespace OR NEW.ref_id<>OLD.ref_id OR NEW.id<>OLD.id
 OR NEW.acquired_ms<>OLD.acquired_ms OR OLD.released_ms IS NOT NULL OR NEW.released_ms IS NULL
BEGIN SELECT RAISE(ABORT,'invalid release'); END;
