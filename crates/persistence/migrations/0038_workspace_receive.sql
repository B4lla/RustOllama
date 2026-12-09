-- F04b/F19c: local bounded receive journal, not a remote receipt.
CREATE TABLE workspace_receive_plan (
 owner_id TEXT NOT NULL, snapshot_id TEXT NOT NULL, project_id TEXT NOT NULL, workspace_id TEXT NOT NULL, revision_id TEXT NOT NULL,
 root_id TEXT NOT NULL, root_revision INTEGER NOT NULL, manifest_hash BLOB NOT NULL CHECK(length(manifest_hash)=32),
 plan_hash BLOB NOT NULL CHECK(length(plan_hash)=32), chunk_bytes INTEGER NOT NULL CHECK(chunk_bytes BETWEEN 1 AND 1048576),
 max_chunks INTEGER NOT NULL CHECK(max_chunks BETWEEN 1 AND 65536), max_files INTEGER NOT NULL CHECK(max_files BETWEEN 1 AND 4096),
 max_file_bytes INTEGER NOT NULL CHECK(max_file_bytes>0), max_total_bytes INTEGER NOT NULL CHECK(max_total_bytes>0),
 blob_count INTEGER NOT NULL CHECK(blob_count BETWEEN 0 AND 4096), chunk_count INTEGER NOT NULL CHECK(chunk_count>=0 AND chunk_count<=max_chunks),
 receive_bytes INTEGER NOT NULL CHECK(receive_bytes>=0), created_ms INTEGER NOT NULL CHECK(created_ms>=0),
 PRIMARY KEY(owner_id,snapshot_id), UNIQUE(owner_id,snapshot_id,workspace_id,revision_id),
 FOREIGN KEY(owner_id,snapshot_id,workspace_id,revision_id) REFERENCES workspace_snapshot_lease(owner_id,snapshot_id,workspace_id,revision_id),
 FOREIGN KEY(owner_id,workspace_id,revision_id) REFERENCES workspace_manifest_binding(owner_id,workspace_id,revision_id),
 FOREIGN KEY(owner_id,project_id,root_id,root_revision) REFERENCES project_root_revision(owner_id,project_id,root_id,revision_no)
) STRICT;
CREATE TABLE workspace_receive_blob (
 owner_id TEXT NOT NULL, snapshot_id TEXT NOT NULL, workspace_id TEXT NOT NULL, revision_id TEXT NOT NULL,
 file_ordinal INTEGER NOT NULL, file_hash BLOB NOT NULL CHECK(length(file_hash)=32), bytes INTEGER NOT NULL CHECK(bytes>=0),
 reuse INTEGER NOT NULL CHECK(reuse IN (0,1)), chunk_count INTEGER NOT NULL CHECK(chunk_count>=0),
 PRIMARY KEY(owner_id,snapshot_id,file_ordinal), UNIQUE(owner_id,snapshot_id,file_hash),
 UNIQUE(owner_id,snapshot_id,file_ordinal,workspace_id),
 FOREIGN KEY(owner_id,snapshot_id,workspace_id,revision_id) REFERENCES workspace_receive_plan(owner_id,snapshot_id,workspace_id,revision_id) DEFERRABLE INITIALLY DEFERRED,
 FOREIGN KEY(owner_id,workspace_id,revision_id,file_ordinal) REFERENCES workspace_manifest_file(owner_id,workspace_id,revision_id,ordinal)
) STRICT;
CREATE TABLE workspace_receive_chunk (
 owner_id TEXT NOT NULL, snapshot_id TEXT NOT NULL, file_ordinal INTEGER NOT NULL, workspace_id TEXT NOT NULL,
 chunk_no INTEGER NOT NULL CHECK(chunk_no>=0), scope_kind INTEGER NOT NULL DEFAULT 1 CHECK(scope_kind=1),
 namespace TEXT NOT NULL DEFAULT 'artifact' CHECK(namespace='artifact'), chunk_ref TEXT NOT NULL,
 chunk_hash BLOB NOT NULL CHECK(length(chunk_hash)=32), bytes INTEGER NOT NULL CHECK(bytes BETWEEN 1 AND 1048576),
 recorded_ms INTEGER NOT NULL CHECK(recorded_ms>=0),
 PRIMARY KEY(owner_id,snapshot_id,file_ordinal,chunk_no),
 UNIQUE(owner_id,workspace_id,chunk_ref),
 FOREIGN KEY(owner_id,snapshot_id,file_ordinal,workspace_id) REFERENCES workspace_receive_blob(owner_id,snapshot_id,file_ordinal,workspace_id),
 FOREIGN KEY(owner_id,scope_kind,workspace_id,namespace,chunk_ref,chunk_hash) REFERENCES cas_ref(owner_id,scope_kind,scope_id,namespace,object_id,blob_hash)
) STRICT;
CREATE TABLE workspace_receive_end (
 owner_id TEXT NOT NULL, snapshot_id TEXT NOT NULL, outcome TEXT NOT NULL CHECK(outcome IN ('verified_local','cancelled')),
 plan_hash BLOB NOT NULL CHECK(length(plan_hash)=32), evidence_hash BLOB NOT NULL CHECK(length(evidence_hash)=32),
 recorded_ms INTEGER NOT NULL CHECK(recorded_ms>=0),
 PRIMARY KEY(owner_id,snapshot_id), FOREIGN KEY(owner_id,snapshot_id) REFERENCES workspace_receive_plan(owner_id,snapshot_id)
) STRICT;
CREATE TRIGGER workspace_receive_blob_birth BEFORE INSERT ON workspace_receive_blob
WHEN EXISTS(SELECT 1 FROM workspace_receive_plan p WHERE p.owner_id=NEW.owner_id AND p.snapshot_id=NEW.snapshot_id)
 OR NOT EXISTS(SELECT 1 FROM workspace_manifest_file f WHERE f.owner_id=NEW.owner_id AND f.workspace_id=NEW.workspace_id AND f.revision_id=NEW.revision_id AND f.ordinal=NEW.file_ordinal AND f.file_hash=NEW.file_hash AND f.bytes=NEW.bytes
 AND f.ordinal=(SELECT min(x.ordinal) FROM workspace_manifest_file x WHERE x.owner_id=f.owner_id AND x.workspace_id=f.workspace_id AND x.revision_id=f.revision_id AND x.file_hash=f.file_hash))
BEGIN SELECT RAISE(ABORT,'receive blob unavailable'); END;
CREATE TRIGGER workspace_receive_plan_birth BEFORE INSERT ON workspace_receive_plan
WHEN NOT EXISTS(SELECT 1 FROM workspace_snapshot_lease s JOIN workspace_manifest_binding b USING(owner_id,workspace_id,revision_id)
 JOIN workspace_revision w USING(owner_id,workspace_id,revision_id)
 JOIN project_root_revision r ON r.owner_id=b.owner_id AND r.project_id=b.project_id AND r.root_id=b.root_id AND r.revision_no=b.root_revision
 JOIN owner_preference_scope o ON o.owner_id=b.owner_id AND o.kind=2 AND o.id=b.project_id AND o.live=1
 JOIN node_identity_epoch n ON n.owner_id=s.owner_id AND n.node_id=s.node_id AND n.epoch=s.epoch
 WHERE s.owner_id=NEW.owner_id AND s.snapshot_id=NEW.snapshot_id AND s.workspace_id=NEW.workspace_id AND s.revision_id=NEW.revision_id
 AND b.project_id=NEW.project_id AND b.root_id=NEW.root_id AND b.root_revision=NEW.root_revision AND r.retired=0 AND r.revision_no=(SELECT max(x.revision_no) FROM project_root_revision x WHERE x.owner_id=r.owner_id AND x.project_id=r.project_id AND x.root_id=r.root_id)
 AND s.released_ms IS NULL AND s.acquired_ms<=NEW.created_ms AND NEW.created_ms<s.expires_ms AND n.revoked_ms IS NULL
 AND s.bytes=b.total_bytes AND b.file_count<=NEW.max_files AND b.total_bytes<=NEW.max_total_bytes AND w.manifest_hash=NEW.manifest_hash)
 OR NEW.blob_count<>(SELECT count(DISTINCT f.file_hash) FROM workspace_manifest_file f WHERE f.owner_id=NEW.owner_id AND f.workspace_id=NEW.workspace_id AND f.revision_id=NEW.revision_id)
 OR NEW.blob_count<>(SELECT count(*) FROM workspace_receive_blob b WHERE b.owner_id=NEW.owner_id AND b.snapshot_id=NEW.snapshot_id)
 OR NEW.chunk_count<>coalesce((SELECT sum(b.chunk_count) FROM workspace_receive_blob b WHERE b.owner_id=NEW.owner_id AND b.snapshot_id=NEW.snapshot_id),0)
 OR NEW.receive_bytes<>coalesce((SELECT sum(b.bytes) FROM workspace_receive_blob b WHERE b.owner_id=NEW.owner_id AND b.snapshot_id=NEW.snapshot_id AND b.reuse=0),0)
 OR EXISTS(SELECT 1 FROM workspace_receive_blob b WHERE b.owner_id=NEW.owner_id AND b.snapshot_id=NEW.snapshot_id AND (b.bytes>NEW.max_file_bytes OR b.chunk_count<>CASE WHEN b.reuse=1 OR b.bytes=0 THEN 0 ELSE 1+(b.bytes-1)/NEW.chunk_bytes END))
BEGIN SELECT RAISE(ABORT,'receive plan unavailable'); END;
CREATE TRIGGER workspace_receive_chunk_birth BEFORE INSERT ON workspace_receive_chunk
WHEN EXISTS(SELECT 1 FROM workspace_receive_end e WHERE e.owner_id=NEW.owner_id AND e.snapshot_id=NEW.snapshot_id)
 OR NOT EXISTS(SELECT 1 FROM workspace_receive_blob b JOIN workspace_receive_plan p USING(owner_id,snapshot_id,workspace_id,revision_id)
 JOIN workspace_snapshot_lease s USING(owner_id,snapshot_id,workspace_id,revision_id)
 JOIN node_identity_epoch n ON n.owner_id=s.owner_id AND n.node_id=s.node_id AND n.epoch=s.epoch
 JOIN cas_ref c ON c.owner_id=b.owner_id AND c.scope_kind=1 AND c.scope_id=b.workspace_id AND c.namespace='artifact' AND c.object_id=NEW.chunk_ref AND c.blob_hash=NEW.chunk_hash
 JOIN cas_blob z ON z.hash=c.blob_hash
 WHERE b.owner_id=NEW.owner_id AND b.snapshot_id=NEW.snapshot_id AND b.file_ordinal=NEW.file_ordinal AND b.workspace_id=NEW.workspace_id AND b.reuse=0
 AND NEW.chunk_no<b.chunk_count AND NEW.bytes=min(p.chunk_bytes,b.bytes-NEW.chunk_no*p.chunk_bytes)
 AND z.bytes=NEW.bytes AND c.deleted_ms IS NULL AND c.created_ms=NEW.recorded_ms
 AND p.created_ms<=NEW.recorded_ms AND s.released_ms IS NULL AND NEW.recorded_ms<s.expires_ms AND n.revoked_ms IS NULL
 AND NOT EXISTS(SELECT 1 FROM workspace_receive_chunk x WHERE x.owner_id=NEW.owner_id AND x.snapshot_id=NEW.snapshot_id AND x.recorded_ms>NEW.recorded_ms))
BEGIN SELECT RAISE(ABORT,'receive chunk unavailable'); END;
CREATE TRIGGER workspace_receive_end_birth BEFORE INSERT ON workspace_receive_end
WHEN NOT EXISTS(SELECT 1 FROM workspace_receive_plan p JOIN workspace_snapshot_lease s USING(owner_id,snapshot_id,workspace_id,revision_id)
 JOIN node_identity_epoch n ON n.owner_id=s.owner_id AND n.node_id=s.node_id AND n.epoch=s.epoch
 WHERE p.owner_id=NEW.owner_id AND p.snapshot_id=NEW.snapshot_id AND p.plan_hash=NEW.plan_hash AND p.created_ms<=NEW.recorded_ms
 AND (NEW.outcome='cancelled' OR (s.released_ms IS NULL AND NEW.recorded_ms<s.expires_ms AND n.revoked_ms IS NULL
 AND p.chunk_count=(SELECT count(*) FROM workspace_receive_chunk c WHERE c.owner_id=p.owner_id AND c.snapshot_id=p.snapshot_id)
 AND p.receive_bytes=coalesce((SELECT sum(c.bytes) FROM workspace_receive_chunk c WHERE c.owner_id=p.owner_id AND c.snapshot_id=p.snapshot_id),0)))
 AND NOT EXISTS(SELECT 1 FROM workspace_receive_chunk c WHERE c.owner_id=p.owner_id AND c.snapshot_id=p.snapshot_id AND c.recorded_ms>NEW.recorded_ms))
BEGIN SELECT RAISE(ABORT,'receive end unavailable'); END;
CREATE TRIGGER workspace_receive_plan_no_update BEFORE UPDATE ON workspace_receive_plan BEGIN SELECT RAISE(ABORT,'receive record immutable'); END;
CREATE TRIGGER workspace_receive_plan_no_delete BEFORE DELETE ON workspace_receive_plan BEGIN SELECT RAISE(ABORT,'receive record retained'); END;
CREATE TRIGGER workspace_receive_blob_no_update BEFORE UPDATE ON workspace_receive_blob BEGIN SELECT RAISE(ABORT,'receive record immutable'); END;
CREATE TRIGGER workspace_receive_blob_no_delete BEFORE DELETE ON workspace_receive_blob BEGIN SELECT RAISE(ABORT,'receive record retained'); END;
CREATE TRIGGER workspace_receive_chunk_no_update BEFORE UPDATE ON workspace_receive_chunk BEGIN SELECT RAISE(ABORT,'receive record immutable'); END;
CREATE TRIGGER workspace_receive_chunk_no_delete BEFORE DELETE ON workspace_receive_chunk BEGIN SELECT RAISE(ABORT,'receive record retained'); END;
CREATE TRIGGER workspace_receive_end_no_update BEFORE UPDATE ON workspace_receive_end BEGIN SELECT RAISE(ABORT,'receive record immutable'); END;
CREATE TRIGGER workspace_receive_end_no_delete BEFORE DELETE ON workspace_receive_end BEGIN SELECT RAISE(ABORT,'receive record retained'); END;
CREATE TRIGGER workspace_receive_release_clock BEFORE UPDATE OF released_ms ON workspace_snapshot_lease
WHEN NEW.released_ms IS NOT NULL AND (EXISTS(SELECT 1 FROM workspace_receive_plan p WHERE p.owner_id=OLD.owner_id AND p.snapshot_id=OLD.snapshot_id AND p.created_ms>NEW.released_ms)
 OR EXISTS(SELECT 1 FROM workspace_receive_chunk c WHERE c.owner_id=OLD.owner_id AND c.snapshot_id=OLD.snapshot_id AND c.recorded_ms>NEW.released_ms)
 OR EXISTS(SELECT 1 FROM workspace_receive_end e WHERE e.owner_id=OLD.owner_id AND e.snapshot_id=OLD.snapshot_id AND e.outcome='verified_local' AND e.recorded_ms>NEW.released_ms))
BEGIN SELECT RAISE(ABORT,'release predates receive journal'); END;
