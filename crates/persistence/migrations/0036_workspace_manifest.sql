-- F04b/F19c: managed, physically reviewed manifest references.
-- Historical v15 revisions are retained, never silently adopted.
CREATE TABLE workspace_manifest_binding (
 owner_id TEXT NOT NULL, workspace_id TEXT NOT NULL, revision_id TEXT NOT NULL,
 project_id TEXT NOT NULL, root_id TEXT NOT NULL, root_revision INTEGER NOT NULL,
 file_count INTEGER NOT NULL CHECK(file_count BETWEEN 0 AND 4096),
 total_bytes INTEGER NOT NULL CHECK(total_bytes>=0), recorded_ms INTEGER NOT NULL CHECK(recorded_ms>=0),
 PRIMARY KEY(owner_id,workspace_id,revision_id),
 FOREIGN KEY(owner_id,workspace_id,revision_id) REFERENCES workspace_revision(owner_id,workspace_id,revision_id),
 FOREIGN KEY(owner_id,project_id,root_id,root_revision) REFERENCES project_root_revision(owner_id,project_id,root_id,revision_no)
) STRICT;
CREATE TABLE workspace_manifest_file (
 owner_id TEXT NOT NULL, workspace_id TEXT NOT NULL, revision_id TEXT NOT NULL,
 ordinal INTEGER NOT NULL CHECK(ordinal BETWEEN 1 AND 4096),
 logical_path TEXT NOT NULL CHECK(length(CAST(logical_path AS BLOB)) BETWEEN 1 AND 1024),
 folded_path TEXT NOT NULL CHECK(folded_path=lower(logical_path)),
 scope_kind INTEGER NOT NULL DEFAULT 1 CHECK(scope_kind=1),
 namespace TEXT NOT NULL DEFAULT 'artifact' CHECK(namespace='artifact'),
 file_ref TEXT NOT NULL, file_hash BLOB NOT NULL CHECK(length(file_hash)=32),
 bytes INTEGER NOT NULL CHECK(bytes>=0), executable INTEGER NOT NULL CHECK(executable IN (0,1)),
 PRIMARY KEY(owner_id,workspace_id,revision_id,ordinal),
 UNIQUE(owner_id,workspace_id,revision_id,folded_path),
 FOREIGN KEY(owner_id,workspace_id,revision_id) REFERENCES workspace_manifest_binding(owner_id,workspace_id,revision_id) DEFERRABLE INITIALLY DEFERRED,
 FOREIGN KEY(owner_id,scope_kind,workspace_id,namespace,file_ref,file_hash) REFERENCES cas_ref(owner_id,scope_kind,scope_id,namespace,object_id,blob_hash)
) STRICT;
CREATE TRIGGER workspace_manifest_file_birth BEFORE INSERT ON workspace_manifest_file
WHEN EXISTS(SELECT 1 FROM workspace_manifest_binding b WHERE b.owner_id=NEW.owner_id AND b.workspace_id=NEW.workspace_id AND b.revision_id=NEW.revision_id)
 OR NEW.ordinal<>coalesce((SELECT max(f.ordinal) FROM workspace_manifest_file f WHERE f.owner_id=NEW.owner_id AND f.workspace_id=NEW.workspace_id AND f.revision_id=NEW.revision_id),0)+1
 OR EXISTS(SELECT 1 FROM workspace_manifest_file f WHERE f.owner_id=NEW.owner_id AND f.workspace_id=NEW.workspace_id AND f.revision_id=NEW.revision_id AND f.logical_path>=NEW.logical_path)
 OR NOT EXISTS(SELECT 1 FROM workspace_revision w JOIN cas_ref c ON c.owner_id=w.owner_id AND c.scope_kind=1 AND c.scope_id=w.workspace_id AND c.namespace='artifact'
 JOIN cas_blob b ON b.hash=c.blob_hash WHERE w.owner_id=NEW.owner_id AND w.workspace_id=NEW.workspace_id AND w.revision_id=NEW.revision_id
 AND c.object_id=NEW.file_ref AND c.blob_hash=NEW.file_hash AND c.deleted_ms IS NULL AND c.created_ms<=w.created_ms AND b.bytes=NEW.bytes)
BEGIN SELECT RAISE(ABORT,'manifest file unavailable'); END;
CREATE TRIGGER workspace_manifest_binding_birth BEFORE INSERT ON workspace_manifest_binding
WHEN NOT EXISTS(SELECT 1 FROM workspace_revision w JOIN owner_project p ON p.owner_id=w.owner_id AND p.workspace_id=w.workspace_id
 JOIN owner_preference_scope s ON s.owner_id=p.owner_id AND s.kind=2 AND s.id=p.project_id AND s.live=1
 JOIN project_root_revision r ON r.owner_id=p.owner_id AND r.project_id=p.project_id
 WHERE w.owner_id=NEW.owner_id AND w.workspace_id=NEW.workspace_id AND w.revision_id=NEW.revision_id AND w.created_ms=NEW.recorded_ms
 AND p.project_id=NEW.project_id AND r.root_id=NEW.root_id AND r.revision_no=NEW.root_revision AND r.retired=0 AND r.recorded_ms<=NEW.recorded_ms
 AND r.revision_no=(SELECT max(x.revision_no) FROM project_root_revision x WHERE x.owner_id=r.owner_id AND x.project_id=r.project_id AND x.root_id=r.root_id)
 AND w.revision_id=(SELECT x.revision_id FROM workspace_revision x WHERE x.owner_id=w.owner_id AND x.workspace_id=w.workspace_id ORDER BY x.epoch DESC,x.seq DESC LIMIT 1))
 OR NEW.file_count<>(SELECT count(*) FROM workspace_manifest_file f WHERE f.owner_id=NEW.owner_id AND f.workspace_id=NEW.workspace_id AND f.revision_id=NEW.revision_id)
 OR NEW.total_bytes<>coalesce((SELECT sum(f.bytes) FROM workspace_manifest_file f WHERE f.owner_id=NEW.owner_id AND f.workspace_id=NEW.workspace_id AND f.revision_id=NEW.revision_id),0)
BEGIN SELECT RAISE(ABORT,'manifest binding unavailable'); END;
CREATE TRIGGER workspace_manifest_binding_no_update BEFORE UPDATE ON workspace_manifest_binding BEGIN SELECT RAISE(ABORT,'manifest immutable'); END;
CREATE TRIGGER workspace_manifest_binding_no_delete BEFORE DELETE ON workspace_manifest_binding BEGIN SELECT RAISE(ABORT,'manifest retained'); END;
CREATE TRIGGER workspace_manifest_file_no_update BEFORE UPDATE ON workspace_manifest_file BEGIN SELECT RAISE(ABORT,'manifest file immutable'); END;
CREATE TRIGGER workspace_manifest_file_no_delete BEFORE DELETE ON workspace_manifest_file BEGIN SELECT RAISE(ABORT,'manifest file retained'); END;
