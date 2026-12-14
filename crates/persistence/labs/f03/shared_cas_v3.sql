-- Dedicated CAS lab only. Durable intent before filesystem changes.
CREATE TABLE cas_recovery(
    id TEXT PRIMARY KEY CHECK(length(id) BETWEEN 1 AND 128 AND id NOT GLOB '*[^a-zA-Z0-9_-]*'),
    sha256 TEXT NOT NULL CHECK(length(sha256)=64 AND sha256 NOT GLOB '*[^0-9a-f]*'),
    bytes INTEGER NOT NULL CHECK(bytes>=0),
    kind TEXT NOT NULL CHECK(kind IN ('repair','orphan')),
    old_hash TEXT CHECK(length(old_hash)=64 AND old_hash NOT GLOB '*[^0-9a-f]*'),
    old_bytes INTEGER CHECK(old_bytes>=0),
    phase TEXT NOT NULL CHECK(phase IN ('prepared','quarantined','purge_intent','completed','restored','cancelled')),
    created_ms INTEGER NOT NULL CHECK(created_ms>=0),
    updated_ms INTEGER NOT NULL CHECK(updated_ms>=created_ms),
    CHECK((old_hash IS NULL AND old_bytes IS NULL) OR (old_hash IS NOT NULL AND old_bytes IS NOT NULL)),
    CHECK(kind<>'orphan' OR (old_hash IS NOT NULL AND old_hash=sha256 AND old_bytes=bytes)),
    CHECK(kind<>'repair' OR phase IN ('prepared','completed','cancelled'))
) STRICT, WITHOUT ROWID;
CREATE UNIQUE INDEX cas_recovery_active_blob ON cas_recovery(sha256)
WHERE phase IN ('prepared','quarantined','purge_intent');
CREATE TRIGGER cas_recovery_no_delete BEFORE DELETE ON cas_recovery
BEGIN SELECT RAISE(ABORT,'recovery history retained'); END;
CREATE TRIGGER cas_recovery_insert BEFORE INSERT ON cas_recovery
WHEN NEW.phase<>'prepared' OR NEW.created_ms<>NEW.updated_ms
 OR (NEW.kind='repair' AND NOT EXISTS(SELECT 1 FROM cas_blob WHERE sha256=NEW.sha256 AND bytes=NEW.bytes))
 OR (NEW.kind='orphan' AND EXISTS(SELECT 1 FROM cas_blob WHERE sha256=NEW.sha256))
BEGIN SELECT RAISE(ABORT,'invalid intent'); END;
CREATE TRIGGER cas_recovery_transition BEFORE UPDATE ON cas_recovery
WHEN NEW.id<>OLD.id OR NEW.sha256<>OLD.sha256 OR NEW.bytes<>OLD.bytes OR NEW.kind<>OLD.kind
 OR NEW.old_hash IS NOT OLD.old_hash OR NEW.old_bytes IS NOT OLD.old_bytes
 OR NEW.created_ms<>OLD.created_ms OR NEW.updated_ms<OLD.updated_ms
 OR NOT ((OLD.phase='prepared' AND NEW.phase='cancelled')
     OR (OLD.kind='repair' AND OLD.phase='prepared' AND NEW.phase='completed')
     OR (OLD.kind='orphan' AND OLD.phase='prepared' AND NEW.phase='quarantined')
     OR (OLD.phase='quarantined' AND NEW.phase IN ('restored','purge_intent'))
     OR (OLD.phase='purge_intent' AND NEW.phase='completed'))
BEGIN SELECT RAISE(ABORT,'invalid recovery transition'); END;
CREATE TRIGGER cas_recovery_block_blob BEFORE INSERT ON cas_blob
WHEN EXISTS(SELECT 1 FROM cas_recovery WHERE sha256=NEW.sha256 AND phase IN ('prepared','quarantined','purge_intent'))
BEGIN SELECT RAISE(ABORT,'recovery active'); END;
CREATE TRIGGER cas_recovery_block_ref BEFORE INSERT ON cas_ref
WHEN EXISTS(SELECT 1 FROM cas_recovery WHERE sha256=NEW.sha256 AND phase IN ('prepared','quarantined','purge_intent'))
BEGIN SELECT RAISE(ABORT,'recovery active'); END;
CREATE TRIGGER cas_recovery_block_reservation BEFORE INSERT ON cas_reservation
WHEN EXISTS(SELECT 1 FROM cas_recovery WHERE sha256=NEW.sha256 AND phase IN ('prepared','quarantined','purge_intent'))
BEGIN SELECT RAISE(ABORT,'recovery active'); END;
CREATE TRIGGER cas_recovery_block_lease BEFORE INSERT ON cas_lease
WHEN EXISTS(SELECT 1 FROM cas_ref r JOIN cas_recovery o USING(sha256)
 WHERE r.scope=NEW.scope AND r.namespace=NEW.namespace AND r.id=NEW.ref_id
 AND o.phase IN ('prepared','quarantined','purge_intent'))
BEGIN SELECT RAISE(ABORT,'recovery active'); END;
CREATE TRIGGER cas_recovery_invalidate_mark AFTER INSERT ON cas_recovery
BEGIN DELETE FROM cas_mark WHERE sha256=NEW.sha256; END;
PRAGMA user_version=3;
