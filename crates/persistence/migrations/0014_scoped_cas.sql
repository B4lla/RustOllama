-- D27/D28/D70: metadata only; no physical file operation or authorization.
CREATE TABLE cas_blob (
 hash BLOB PRIMARY KEY NOT NULL CHECK(length(hash)=32),
 bytes INTEGER NOT NULL CHECK(bytes>=0),
 committed_ms INTEGER NOT NULL CHECK(committed_ms>=0)
) STRICT;
CREATE TABLE cas_ref (
 owner_id TEXT NOT NULL, scope_kind INTEGER NOT NULL CHECK(scope_kind BETWEEN 0 AND 3),
 scope_id TEXT NOT NULL, namespace TEXT NOT NULL CHECK(namespace IN ('model','attachment','revision','artifact')),
 object_id TEXT NOT NULL CHECK(length(object_id) BETWEEN 1 AND 128 AND object_id NOT GLOB '*[^a-zA-Z0-9_-]*'),
 blob_hash BLOB REFERENCES cas_blob(hash),
 created_ms INTEGER NOT NULL CHECK(created_ms>=0),
 deleted_ms INTEGER CHECK(deleted_ms>=created_ms),
 pinned INTEGER NOT NULL DEFAULT 0 CHECK(pinned IN (0,1)),
 PRIMARY KEY(owner_id,scope_kind,scope_id,namespace,object_id),
 UNIQUE(owner_id,scope_kind,scope_id,namespace,object_id,blob_hash),
 CHECK((deleted_ms IS NULL AND blob_hash IS NOT NULL) OR (deleted_ms IS NOT NULL AND blob_hash IS NULL AND pinned=0))
) STRICT;
CREATE INDEX cas_ref_blob ON cas_ref(blob_hash) WHERE blob_hash IS NOT NULL;
CREATE TABLE cas_lease (
 owner_id TEXT NOT NULL, scope_kind INTEGER NOT NULL, scope_id TEXT NOT NULL, namespace TEXT NOT NULL, object_id TEXT NOT NULL,
 lease_id TEXT NOT NULL CHECK(length(lease_id) BETWEEN 1 AND 128 AND lease_id NOT GLOB '*[^a-zA-Z0-9_-]*'),
 acquired_ms INTEGER NOT NULL CHECK(acquired_ms>=0), expires_ms INTEGER NOT NULL CHECK(expires_ms>acquired_ms),
 released_ms INTEGER CHECK(released_ms>=acquired_ms),
 PRIMARY KEY(owner_id,lease_id),
 FOREIGN KEY(owner_id,scope_kind,scope_id,namespace,object_id) REFERENCES cas_ref(owner_id,scope_kind,scope_id,namespace,object_id)
) STRICT;
CREATE INDEX cas_lease_active ON cas_lease(owner_id,scope_kind,scope_id,namespace,object_id) WHERE released_ms IS NULL;
CREATE TRIGGER cas_blob_birth BEFORE INSERT ON cas_blob
WHEN EXISTS(SELECT 1 FROM cas_blob WHERE hash=NEW.hash)
BEGIN SELECT RAISE(ABORT,'blob identity already recorded'); END;
CREATE TRIGGER cas_blob_no_update BEFORE UPDATE ON cas_blob BEGIN SELECT RAISE(ABORT,'blob metadata immutable'); END;
-- GC needs a verified physical deletion protocol. No SQL-only deletion path.
CREATE TRIGGER cas_blob_no_delete BEFORE DELETE ON cas_blob BEGIN SELECT RAISE(ABORT,'blob collection not enabled'); END;
CREATE TRIGGER cas_ref_birth BEFORE INSERT ON cas_ref
WHEN NEW.deleted_ms IS NOT NULL OR EXISTS(SELECT 1 FROM cas_ref WHERE owner_id=NEW.owner_id AND scope_kind=NEW.scope_kind AND scope_id=NEW.scope_id AND namespace=NEW.namespace AND object_id=NEW.object_id)
 OR NOT EXISTS(SELECT 1 FROM owner_preference_scope s JOIN local_owner l USING(owner_id)
 WHERE s.owner_id=NEW.owner_id AND s.kind=NEW.scope_kind AND s.id=NEW.scope_id AND s.live=1)
 OR NOT EXISTS(SELECT 1 FROM cas_blob b WHERE b.hash=NEW.blob_hash AND b.committed_ms<=NEW.created_ms)
BEGIN SELECT RAISE(ABORT,'CAS reference unavailable'); END;
CREATE TRIGGER cas_ref_transition BEFORE UPDATE ON cas_ref
WHEN OLD.deleted_ms IS NOT NULL OR NEW.owner_id<>OLD.owner_id OR NEW.scope_kind<>OLD.scope_kind OR NEW.scope_id<>OLD.scope_id
 OR NEW.namespace<>OLD.namespace OR NEW.object_id<>OLD.object_id OR NEW.created_ms<>OLD.created_ms
 OR NOT ((NEW.deleted_ms IS NULL AND NEW.blob_hash IS OLD.blob_hash)
 OR (NEW.deleted_ms IS NOT NULL AND OLD.pinned=0 AND NEW.pinned=0 AND NEW.blob_hash IS NULL AND NOT EXISTS(
 SELECT 1 FROM cas_lease l WHERE l.owner_id=OLD.owner_id AND l.scope_kind=OLD.scope_kind AND l.scope_id=OLD.scope_id
 AND l.namespace=OLD.namespace AND l.object_id=OLD.object_id AND (l.released_ms IS NULL OR l.released_ms>NEW.deleted_ms))))
BEGIN SELECT RAISE(ABORT,'CAS reference transition unavailable'); END;
CREATE TRIGGER cas_ref_no_delete BEFORE DELETE ON cas_ref BEGIN SELECT RAISE(ABORT,'CAS tombstone retained'); END;
CREATE TRIGGER cas_lease_birth BEFORE INSERT ON cas_lease
WHEN NEW.released_ms IS NOT NULL OR EXISTS(SELECT 1 FROM cas_lease WHERE owner_id=NEW.owner_id AND lease_id=NEW.lease_id)
 OR NOT EXISTS(SELECT 1 FROM cas_ref r JOIN owner_preference_scope s ON s.owner_id=r.owner_id AND s.kind=r.scope_kind AND s.id=r.scope_id
 JOIN local_owner l ON l.owner_id=r.owner_id WHERE r.owner_id=NEW.owner_id AND r.scope_kind=NEW.scope_kind AND r.scope_id=NEW.scope_id
 AND r.namespace=NEW.namespace AND r.object_id=NEW.object_id AND r.deleted_ms IS NULL AND r.created_ms<=NEW.acquired_ms AND s.live=1)
BEGIN SELECT RAISE(ABORT,'CAS lease unavailable'); END;
CREATE TRIGGER cas_lease_release BEFORE UPDATE ON cas_lease
WHEN OLD.released_ms IS NOT NULL OR NEW.released_ms IS NULL OR NEW.owner_id<>OLD.owner_id OR NEW.lease_id<>OLD.lease_id
 OR NEW.scope_kind<>OLD.scope_kind OR NEW.scope_id<>OLD.scope_id OR NEW.namespace<>OLD.namespace OR NEW.object_id<>OLD.object_id
 OR NEW.acquired_ms<>OLD.acquired_ms OR NEW.expires_ms<>OLD.expires_ms
BEGIN SELECT RAISE(ABORT,'CAS lease release only'); END;
CREATE TRIGGER cas_lease_no_delete BEFORE DELETE ON cas_lease BEGIN SELECT RAISE(ABORT,'CAS lease history retained'); END;
