-- Explicit lab v1 -> v2, under the exclusive root lock and transaction.
CREATE TABLE cas_maintenance(
    singleton INTEGER PRIMARY KEY CHECK(singleton=1),
    observed_ms INTEGER NOT NULL CHECK(observed_ms>=0)
) STRICT;
INSERT INTO cas_maintenance VALUES(1,0);
CREATE TABLE cas_mark(
    sha256 TEXT PRIMARY KEY CHECK(length(sha256)=64 AND sha256 NOT GLOB '*[^0-9a-f]*'),
    bytes INTEGER NOT NULL CHECK(bytes>=0),
    registered INTEGER NOT NULL CHECK(registered IN (0,1)),
    first_seen_ms INTEGER NOT NULL CHECK(first_seen_ms>=0)
) STRICT, WITHOUT ROWID;
CREATE TABLE cas_reservation(
    scope TEXT NOT NULL CHECK(length(scope) BETWEEN 1 AND 1024 AND json_valid(scope)),
    id TEXT NOT NULL CHECK(length(id) BETWEEN 1 AND 128 AND id NOT GLOB '*[^a-zA-Z0-9_-]*'),
    namespace TEXT NOT NULL CHECK(namespace IN ('model','attachment','revision','artifact')),
    ref_id TEXT NOT NULL CHECK(length(ref_id) BETWEEN 1 AND 128 AND ref_id NOT GLOB '*[^a-zA-Z0-9_-]*'),
    sha256 TEXT NOT NULL CHECK(length(sha256)=64 AND sha256 NOT GLOB '*[^0-9a-f]*'),
    bytes INTEGER NOT NULL CHECK(bytes>=0),
    created_ms INTEGER NOT NULL CHECK(created_ms>=0),
    closed_ms INTEGER CHECK(closed_ms>=created_ms),
    outcome TEXT CHECK(outcome IN ('consumed','cancelled')),
    CHECK((closed_ms IS NULL AND outcome IS NULL) OR (closed_ms IS NOT NULL AND outcome IS NOT NULL)),
    PRIMARY KEY(scope,id)
) STRICT, WITHOUT ROWID;
CREATE UNIQUE INDEX cas_reservation_active_ref ON cas_reservation(scope,namespace,ref_id) WHERE closed_ms IS NULL;
CREATE INDEX cas_reservation_active_blob ON cas_reservation(sha256) WHERE closed_ms IS NULL;
CREATE TRIGGER cas_maintenance_no_delete BEFORE DELETE ON cas_maintenance BEGIN SELECT RAISE(ABORT,'clock retained'); END;
CREATE TRIGGER cas_maintenance_clock BEFORE UPDATE ON cas_maintenance WHEN NEW.singleton<>OLD.singleton OR NEW.observed_ms<OLD.observed_ms
BEGIN SELECT RAISE(ABORT,'clock rollback'); END;
CREATE TRIGGER cas_reservation_no_delete BEFORE DELETE ON cas_reservation BEGIN SELECT RAISE(ABORT,'reservation tombstone retained'); END;
CREATE TRIGGER cas_reservation_insert BEFORE INSERT ON cas_reservation
WHEN NEW.closed_ms IS NOT NULL OR EXISTS(SELECT 1 FROM cas_ref WHERE scope=NEW.scope AND namespace=NEW.namespace AND id=NEW.ref_id)
BEGIN SELECT RAISE(ABORT,'invalid reservation'); END;
CREATE TRIGGER cas_reservation_close BEFORE UPDATE ON cas_reservation
WHEN NEW.scope<>OLD.scope OR NEW.id<>OLD.id OR NEW.namespace<>OLD.namespace OR NEW.ref_id<>OLD.ref_id
 OR NEW.sha256<>OLD.sha256 OR NEW.bytes<>OLD.bytes OR NEW.created_ms<>OLD.created_ms OR OLD.closed_ms IS NOT NULL OR NEW.closed_ms IS NULL
 OR (NEW.outcome='consumed' AND NOT EXISTS(SELECT 1 FROM cas_ref r JOIN cas_blob b USING(sha256)
     WHERE r.scope=NEW.scope AND r.namespace=NEW.namespace AND r.id=NEW.ref_id
       AND r.sha256=NEW.sha256 AND b.bytes=NEW.bytes AND r.retired_ms IS NULL AND r.created_ms=NEW.closed_ms))
BEGIN SELECT RAISE(ABORT,'invalid reservation close'); END;
CREATE TRIGGER cas_mark_ref AFTER INSERT ON cas_ref BEGIN DELETE FROM cas_mark WHERE sha256=NEW.sha256; END;
CREATE TRIGGER cas_mark_blob AFTER INSERT ON cas_blob BEGIN DELETE FROM cas_mark WHERE sha256=NEW.sha256; END;
CREATE TRIGGER cas_mark_reservation AFTER INSERT ON cas_reservation BEGIN DELETE FROM cas_mark WHERE sha256=NEW.sha256; END;
PRAGMA user_version=2;
