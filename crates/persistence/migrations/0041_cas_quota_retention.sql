-- F01/F03/D17/D28/D70: explicit quota revisions, tombstone evidence,
-- reviewed GC of physical orphans NEVER recorded in cas_blob. No automatic GC.
CREATE TABLE cas_quota_revision (
 owner_id TEXT NOT NULL, scope_kind INTEGER NOT NULL CHECK(scope_kind BETWEEN 0 AND 3), scope_id TEXT NOT NULL,
 revision_no INTEGER NOT NULL CHECK(revision_no>0), max_logical_bytes INTEGER NOT NULL CHECK(max_logical_bytes>=0),
 max_refs INTEGER NOT NULL CHECK(max_refs>=0),
 max_total_bytes INTEGER CHECK(max_total_bytes>0), max_staging_bytes INTEGER CHECK(max_staging_bytes>0),
 max_blob_bytes INTEGER CHECK(max_blob_bytes>0), max_entries INTEGER CHECK(max_entries BETWEEN 1 AND 100000),
 min_free_bytes INTEGER CHECK(min_free_bytes>=0), actor_ref TEXT NOT NULL CHECK(length(actor_ref) BETWEEN 1 AND 128 AND actor_ref NOT GLOB '*[^a-zA-Z0-9_-]*'),
 evidence_hash BLOB NOT NULL CHECK(length(evidence_hash)=32), recorded_ms INTEGER NOT NULL CHECK(recorded_ms>=0),
 PRIMARY KEY(owner_id,scope_kind,scope_id,revision_no),
 CHECK((scope_kind=0 AND scope_id='global' AND max_total_bytes IS NOT NULL AND max_staging_bytes IS NOT NULL AND max_blob_bytes IS NOT NULL AND max_entries IS NOT NULL AND min_free_bytes IS NOT NULL
 AND max_blob_bytes<=min(max_total_bytes,max_staging_bytes) AND max_staging_bytes<=max_total_bytes)
 OR (scope_kind<>0 AND max_total_bytes IS NULL AND max_staging_bytes IS NULL AND max_blob_bytes IS NULL AND max_entries IS NULL AND min_free_bytes IS NULL))
) STRICT;
CREATE VIEW cas_quota_current AS
 SELECT q.* FROM cas_quota_revision q WHERE q.revision_no=(SELECT max(x.revision_no) FROM cas_quota_revision x WHERE x.owner_id=q.owner_id AND x.scope_kind=q.scope_kind AND x.scope_id=q.scope_id);
-- Global logical charge includes every live ref of owner (including retired
-- scopes); exact non-global scope charged separately. Dedup is physical only.
CREATE VIEW cas_quota_usage AS
 SELECT r.owner_id,r.scope_kind,r.scope_id,count(*) AS refs,coalesce(sum(b.bytes),0) AS bytes
 FROM cas_ref r JOIN cas_blob b ON b.hash=r.blob_hash WHERE r.deleted_ms IS NULL AND r.scope_kind<>0 GROUP BY r.owner_id,r.scope_kind,r.scope_id
 UNION ALL
 SELECT r.owner_id,0,'global',count(*),coalesce(sum(b.bytes),0)
 FROM cas_ref r JOIN cas_blob b ON b.hash=r.blob_hash WHERE r.deleted_ms IS NULL GROUP BY r.owner_id;
CREATE TRIGGER cas_quota_revision_birth BEFORE INSERT ON cas_quota_revision
WHEN NOT EXISTS(SELECT 1 FROM owner_preference_scope s WHERE s.owner_id=NEW.owner_id AND s.kind=NEW.scope_kind AND s.id=NEW.scope_id AND s.live=1)
 OR NEW.revision_no<>coalesce((SELECT max(q.revision_no) FROM cas_quota_revision q WHERE q.owner_id=NEW.owner_id AND q.scope_kind=NEW.scope_kind AND q.scope_id=NEW.scope_id),0)+1
 OR EXISTS(SELECT 1 FROM cas_quota_revision q WHERE q.owner_id=NEW.owner_id AND q.scope_kind=NEW.scope_kind AND q.scope_id=NEW.scope_id AND q.recorded_ms>NEW.recorded_ms)
BEGIN SELECT RAISE(ABORT,'quota revision unavailable'); END;
CREATE TRIGGER cas_quota_ref_guard BEFORE INSERT ON cas_ref
WHEN EXISTS(SELECT 1 FROM cas_quota_current q LEFT JOIN cas_quota_usage u USING(owner_id,scope_kind,scope_id)
 JOIN cas_blob b ON b.hash=NEW.blob_hash WHERE q.owner_id=NEW.owner_id AND (q.scope_kind=0 OR (q.scope_kind=NEW.scope_kind AND q.scope_id=NEW.scope_id))
 AND (q.recorded_ms>NEW.created_ms OR coalesce(u.refs,0)>=q.max_refs OR b.bytes>q.max_logical_bytes-coalesce(u.bytes,0)))
BEGIN SELECT RAISE(ABORT,'CAS logical quota unavailable'); END;
-- Tombstones pre-v41 remain as-is: do not infer a lost hash.
CREATE TABLE cas_retirement_receipt (
 owner_id TEXT NOT NULL, scope_kind INTEGER NOT NULL, scope_id TEXT NOT NULL, namespace TEXT NOT NULL, object_id TEXT NOT NULL,
 blob_hash BLOB NOT NULL REFERENCES cas_blob(hash), created_ms INTEGER NOT NULL, retired_ms INTEGER NOT NULL CHECK(retired_ms>=created_ms),
 PRIMARY KEY(owner_id,scope_kind,scope_id,namespace,object_id),
 FOREIGN KEY(owner_id,scope_kind,scope_id,namespace,object_id) REFERENCES cas_ref(owner_id,scope_kind,scope_id,namespace,object_id)
) STRICT;
CREATE TRIGGER cas_retirement_receipt_birth BEFORE INSERT ON cas_retirement_receipt
WHEN NOT EXISTS(SELECT 1 FROM cas_ref r WHERE r.owner_id=NEW.owner_id AND r.scope_kind=NEW.scope_kind AND r.scope_id=NEW.scope_id AND r.namespace=NEW.namespace AND r.object_id=NEW.object_id
 AND r.created_ms=NEW.created_ms AND r.deleted_ms=NEW.retired_ms AND r.blob_hash IS NULL AND r.pinned=0)
BEGIN SELECT RAISE(ABORT,'retirement receipt unavailable'); END;
CREATE TRIGGER cas_retirement_capture AFTER UPDATE OF deleted_ms ON cas_ref
WHEN OLD.deleted_ms IS NULL AND NEW.deleted_ms IS NOT NULL
BEGIN INSERT INTO cas_retirement_receipt VALUES(OLD.owner_id,OLD.scope_kind,OLD.scope_id,OLD.namespace,OLD.object_id,OLD.blob_hash,OLD.created_ms,NEW.deleted_ms); END;
CREATE TABLE cas_orphan_mark (
 owner_id TEXT NOT NULL, mark_id TEXT NOT NULL CHECK(length(mark_id) BETWEEN 1 AND 128 AND mark_id NOT GLOB '*[^a-zA-Z0-9_-]*'),
 hash BLOB NOT NULL CHECK(length(hash)=32), bytes INTEGER NOT NULL CHECK(bytes>=0),
 preview_hash BLOB NOT NULL CHECK(length(preview_hash)=32), marked_ms INTEGER NOT NULL CHECK(marked_ms>=0),
 eligible_ms INTEGER NOT NULL CHECK(eligible_ms-marked_ms=86400000),
 PRIMARY KEY(owner_id,mark_id)
) STRICT;
CREATE INDEX cas_orphan_mark_hash ON cas_orphan_mark(hash);
CREATE TABLE cas_orphan_sweep (
 owner_id TEXT NOT NULL, mark_id TEXT NOT NULL, review_hash BLOB NOT NULL CHECK(length(review_hash)=32),
 evidence_hash BLOB NOT NULL CHECK(length(evidence_hash)=32), recorded_ms INTEGER NOT NULL CHECK(recorded_ms>=0),
 PRIMARY KEY(owner_id,mark_id), FOREIGN KEY(owner_id,mark_id) REFERENCES cas_orphan_mark(owner_id,mark_id)
) STRICT;
CREATE TABLE cas_orphan_end (
 owner_id TEXT NOT NULL, mark_id TEXT NOT NULL, outcome TEXT NOT NULL CHECK(outcome IN ('cancelled','retained','absence_observed')),
 evidence_hash BLOB NOT NULL CHECK(length(evidence_hash)=32), recorded_ms INTEGER NOT NULL CHECK(recorded_ms>=0),
 PRIMARY KEY(owner_id,mark_id), FOREIGN KEY(owner_id,mark_id) REFERENCES cas_orphan_mark(owner_id,mark_id)
) STRICT;
CREATE VIEW cas_orphan_pending AS
 SELECT m.* FROM cas_orphan_mark m JOIN cas_orphan_sweep s USING(owner_id,mark_id)
 WHERE NOT EXISTS(SELECT 1 FROM cas_orphan_end e WHERE e.owner_id=m.owner_id AND e.mark_id=m.mark_id);
CREATE TRIGGER cas_orphan_mark_birth BEFORE INSERT ON cas_orphan_mark
WHEN NOT EXISTS(SELECT 1 FROM local_owner l WHERE l.owner_id=NEW.owner_id)
 OR EXISTS(SELECT 1 FROM cas_blob b WHERE b.hash=NEW.hash)
 OR EXISTS(SELECT 1 FROM cas_orphan_mark m LEFT JOIN cas_orphan_end e USING(owner_id,mark_id)
 WHERE m.hash=NEW.hash AND (e.mark_id IS NULL OR e.recorded_ms>NEW.marked_ms))
BEGIN SELECT RAISE(ABORT,'orphan mark unavailable'); END;
CREATE TRIGGER cas_orphan_sweep_birth BEFORE INSERT ON cas_orphan_sweep
WHEN NOT EXISTS(SELECT 1 FROM cas_orphan_mark m WHERE m.owner_id=NEW.owner_id AND m.mark_id=NEW.mark_id AND m.eligible_ms<=NEW.recorded_ms
 AND NOT EXISTS(SELECT 1 FROM cas_blob b WHERE b.hash=m.hash)
 AND NOT EXISTS(SELECT 1 FROM cas_orphan_end e WHERE e.owner_id=m.owner_id AND e.mark_id=m.mark_id))
BEGIN SELECT RAISE(ABORT,'orphan sweep unavailable'); END;
CREATE TRIGGER cas_orphan_end_birth BEFORE INSERT ON cas_orphan_end
WHEN NOT EXISTS(SELECT 1 FROM cas_orphan_mark m LEFT JOIN cas_orphan_sweep s USING(owner_id,mark_id)
 WHERE m.owner_id=NEW.owner_id AND m.mark_id=NEW.mark_id AND m.marked_ms<=NEW.recorded_ms
 AND ((NEW.outcome='cancelled' AND s.mark_id IS NULL) OR (NEW.outcome IN ('retained','absence_observed') AND s.recorded_ms<=NEW.recorded_ms AND NOT EXISTS(SELECT 1 FROM cas_blob b WHERE b.hash=m.hash))))
BEGIN SELECT RAISE(ABORT,'orphan end unavailable'); END;
-- A crash after sweep intent and before receipt must never permit adoption
-- until the host explicitly reconciles that exact file.
CREATE TRIGGER cas_orphan_adoption_guard BEFORE INSERT ON cas_blob
WHEN EXISTS(SELECT 1 FROM cas_orphan_pending m WHERE m.hash=NEW.hash)
BEGIN SELECT RAISE(ABORT,'orphan sweep unresolved'); END;
CREATE TRIGGER cas_quota_revision_no_update BEFORE UPDATE ON cas_quota_revision BEGIN SELECT RAISE(ABORT,'retention record immutable'); END;
CREATE TRIGGER cas_quota_revision_no_delete BEFORE DELETE ON cas_quota_revision BEGIN SELECT RAISE(ABORT,'retention history retained'); END;
CREATE TRIGGER cas_retirement_receipt_no_update BEFORE UPDATE ON cas_retirement_receipt BEGIN SELECT RAISE(ABORT,'retention record immutable'); END;
CREATE TRIGGER cas_retirement_receipt_no_delete BEFORE DELETE ON cas_retirement_receipt BEGIN SELECT RAISE(ABORT,'retention history retained'); END;
CREATE TRIGGER cas_orphan_mark_no_update BEFORE UPDATE ON cas_orphan_mark BEGIN SELECT RAISE(ABORT,'retention record immutable'); END;
CREATE TRIGGER cas_orphan_mark_no_delete BEFORE DELETE ON cas_orphan_mark BEGIN SELECT RAISE(ABORT,'retention history retained'); END;
CREATE TRIGGER cas_orphan_sweep_no_update BEFORE UPDATE ON cas_orphan_sweep BEGIN SELECT RAISE(ABORT,'retention record immutable'); END;
CREATE TRIGGER cas_orphan_sweep_no_delete BEFORE DELETE ON cas_orphan_sweep BEGIN SELECT RAISE(ABORT,'retention history retained'); END;
CREATE TRIGGER cas_orphan_end_no_update BEFORE UPDATE ON cas_orphan_end BEGIN SELECT RAISE(ABORT,'retention record immutable'); END;
CREATE TRIGGER cas_orphan_end_no_delete BEFORE DELETE ON cas_orphan_end BEGIN SELECT RAISE(ABORT,'retention history retained'); END;
CREATE TRIGGER cas_retirement_receipt_duplicate BEFORE INSERT ON cas_retirement_receipt WHEN EXISTS(SELECT 1 FROM cas_retirement_receipt p WHERE p.owner_id=NEW.owner_id AND p.scope_kind=NEW.scope_kind AND p.scope_id=NEW.scope_id AND p.namespace=NEW.namespace AND p.object_id=NEW.object_id) BEGIN SELECT RAISE(ABORT,'identity retained'); END;
CREATE TRIGGER cas_orphan_mark_duplicate BEFORE INSERT ON cas_orphan_mark WHEN EXISTS(SELECT 1 FROM cas_orphan_mark p WHERE p.owner_id=NEW.owner_id AND p.mark_id=NEW.mark_id) BEGIN SELECT RAISE(ABORT,'identity retained'); END;
CREATE TRIGGER cas_orphan_sweep_duplicate BEFORE INSERT ON cas_orphan_sweep WHEN EXISTS(SELECT 1 FROM cas_orphan_sweep p WHERE p.owner_id=NEW.owner_id AND p.mark_id=NEW.mark_id) BEGIN SELECT RAISE(ABORT,'identity retained'); END;
CREATE TRIGGER cas_orphan_end_duplicate BEFORE INSERT ON cas_orphan_end WHEN EXISTS(SELECT 1 FROM cas_orphan_end p WHERE p.owner_id=NEW.owner_id AND p.mark_id=NEW.mark_id) BEGIN SELECT RAISE(ABORT,'identity retained'); END;
