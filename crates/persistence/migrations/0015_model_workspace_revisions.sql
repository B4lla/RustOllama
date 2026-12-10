-- F03 and F04b/F19c: immutable manifest identities, not imported files.
CREATE TABLE model_revision (
 owner_id TEXT NOT NULL, model_id TEXT NOT NULL CHECK(length(model_id) BETWEEN 1 AND 128 AND model_id NOT GLOB '*[^a-zA-Z0-9_-]*'),
 revision_no INTEGER NOT NULL CHECK(revision_no>0), created_ms INTEGER NOT NULL CHECK(created_ms>=0),
 scope_kind INTEGER NOT NULL DEFAULT 0 CHECK(scope_kind=0), scope_id TEXT NOT NULL DEFAULT 'global' CHECK(scope_id='global'),
 namespace TEXT NOT NULL DEFAULT 'model' CHECK(namespace='model'),
 manifest_ref TEXT NOT NULL, manifest_hash BLOB NOT NULL CHECK(length(manifest_hash)=32),
 PRIMARY KEY(owner_id,model_id,revision_no),
 FOREIGN KEY(owner_id,scope_kind,scope_id,namespace,manifest_ref,manifest_hash) REFERENCES cas_ref(owner_id,scope_kind,scope_id,namespace,object_id,blob_hash)
) STRICT;
CREATE TABLE model_tag_revision (
 owner_id TEXT NOT NULL, tag TEXT NOT NULL CHECK(length(tag) BETWEEN 1 AND 128 AND tag NOT GLOB '*[^a-zA-Z0-9_.-]*'),
 version INTEGER NOT NULL CHECK(version>0), model_id TEXT, revision_no INTEGER, recorded_ms INTEGER NOT NULL CHECK(recorded_ms>=0),
 PRIMARY KEY(owner_id,tag,version),
 FOREIGN KEY(owner_id,model_id,revision_no) REFERENCES model_revision(owner_id,model_id,revision_no),
 CHECK((model_id IS NULL)=(revision_no IS NULL))
) STRICT;
CREATE TABLE workspace_revision (
 owner_id TEXT NOT NULL, workspace_id TEXT NOT NULL, revision_id TEXT NOT NULL CHECK(length(revision_id) BETWEEN 1 AND 128 AND revision_id NOT GLOB '*[^a-zA-Z0-9_-]*'),
 epoch INTEGER NOT NULL CHECK(epoch>0), seq INTEGER NOT NULL CHECK(seq>0), parent_id TEXT,
 created_ms INTEGER NOT NULL CHECK(created_ms>=0),
 scope_kind INTEGER NOT NULL DEFAULT 1 CHECK(scope_kind=1), namespace TEXT NOT NULL DEFAULT 'revision' CHECK(namespace='revision'),
 manifest_ref TEXT NOT NULL, manifest_hash BLOB NOT NULL CHECK(length(manifest_hash)=32),
 PRIMARY KEY(owner_id,workspace_id,revision_id), UNIQUE(owner_id,workspace_id,epoch,seq),
 FOREIGN KEY(owner_id,workspace_id) REFERENCES owner_workspace(owner_id,workspace_id),
 FOREIGN KEY(owner_id,workspace_id,parent_id) REFERENCES workspace_revision(owner_id,workspace_id,revision_id),
 FOREIGN KEY(owner_id,scope_kind,workspace_id,namespace,manifest_ref,manifest_hash) REFERENCES cas_ref(owner_id,scope_kind,scope_id,namespace,object_id,blob_hash),
 CHECK((seq=1 AND parent_id IS NULL) OR (seq>1 AND parent_id IS NOT NULL))
) STRICT;
CREATE TRIGGER model_revision_birth BEFORE INSERT ON model_revision
WHEN NEW.revision_no<>coalesce((SELECT max(revision_no) FROM model_revision WHERE owner_id=NEW.owner_id AND model_id=NEW.model_id),0)+1
 OR EXISTS(SELECT 1 FROM model_revision p WHERE p.owner_id=NEW.owner_id AND p.model_id=NEW.model_id AND p.revision_no=NEW.revision_no-1 AND p.created_ms>NEW.created_ms)
 OR NOT EXISTS(SELECT 1 FROM cas_ref r WHERE r.owner_id=NEW.owner_id AND r.scope_kind=0 AND r.scope_id='global' AND r.namespace='model'
 AND r.object_id=NEW.manifest_ref AND r.blob_hash=NEW.manifest_hash AND r.deleted_ms IS NULL AND r.created_ms<=NEW.created_ms)
BEGIN SELECT RAISE(ABORT,'model revision unavailable'); END;
CREATE TRIGGER model_revision_no_update BEFORE UPDATE ON model_revision BEGIN SELECT RAISE(ABORT,'model revision immutable'); END;
CREATE TRIGGER model_revision_no_delete BEFORE DELETE ON model_revision BEGIN SELECT RAISE(ABORT,'model revision retained'); END;
CREATE TRIGGER model_tag_birth BEFORE INSERT ON model_tag_revision
WHEN NEW.version<>coalesce((SELECT max(version) FROM model_tag_revision WHERE owner_id=NEW.owner_id AND tag=NEW.tag),0)+1
 OR NOT EXISTS(SELECT 1 FROM local_owner WHERE owner_id=NEW.owner_id)
 OR (NEW.model_id IS NULL AND NEW.version=1)
 OR (NEW.model_id IS NOT NULL AND NOT EXISTS(SELECT 1 FROM model_revision m WHERE m.owner_id=NEW.owner_id AND m.model_id=NEW.model_id AND m.revision_no=NEW.revision_no AND m.created_ms<=NEW.recorded_ms))
 OR EXISTS(SELECT 1 FROM model_tag_revision t WHERE t.owner_id=NEW.owner_id AND t.tag=NEW.tag AND t.version=NEW.version-1 AND t.recorded_ms>NEW.recorded_ms)
BEGIN SELECT RAISE(ABORT,'tag version unavailable'); END;
CREATE TRIGGER model_tag_no_update BEFORE UPDATE ON model_tag_revision BEGIN SELECT RAISE(ABORT,'tag history immutable'); END;
CREATE TRIGGER model_tag_no_delete BEFORE DELETE ON model_tag_revision BEGIN SELECT RAISE(ABORT,'tag history retained'); END;
CREATE TRIGGER workspace_revision_birth BEFORE INSERT ON workspace_revision
WHEN EXISTS(SELECT 1 FROM workspace_revision WHERE owner_id=NEW.owner_id AND workspace_id=NEW.workspace_id AND (revision_id=NEW.revision_id OR (epoch=NEW.epoch AND seq=NEW.seq)))
 OR NOT EXISTS(SELECT 1 FROM owner_workspace WHERE owner_id=NEW.owner_id AND workspace_id=NEW.workspace_id AND retired=0)
 OR (NEW.seq=1 AND NEW.epoch<>coalesce((SELECT max(epoch) FROM workspace_revision WHERE owner_id=NEW.owner_id AND workspace_id=NEW.workspace_id),0)+1)
 OR (NEW.seq=1 AND EXISTS(SELECT 1 FROM workspace_revision p WHERE p.owner_id=NEW.owner_id AND p.workspace_id=NEW.workspace_id AND p.created_ms>NEW.created_ms))
 OR (NEW.seq>1 AND (NEW.epoch<>(SELECT max(epoch) FROM workspace_revision WHERE owner_id=NEW.owner_id AND workspace_id=NEW.workspace_id)
 OR NOT EXISTS(SELECT 1 FROM workspace_revision p WHERE p.owner_id=NEW.owner_id AND p.workspace_id=NEW.workspace_id
 AND p.revision_id=NEW.parent_id AND p.epoch=NEW.epoch AND p.seq=NEW.seq-1 AND p.created_ms<=NEW.created_ms)))
 OR NOT EXISTS(SELECT 1 FROM cas_ref r WHERE r.owner_id=NEW.owner_id AND r.scope_kind=1 AND r.scope_id=NEW.workspace_id AND r.namespace='revision'
 AND r.object_id=NEW.manifest_ref AND r.blob_hash=NEW.manifest_hash AND r.deleted_ms IS NULL AND r.created_ms<=NEW.created_ms)
BEGIN SELECT RAISE(ABORT,'workspace revision unavailable'); END;
CREATE TRIGGER workspace_revision_no_update BEFORE UPDATE ON workspace_revision BEGIN SELECT RAISE(ABORT,'workspace revision immutable'); END;
CREATE TRIGGER workspace_revision_no_delete BEFORE DELETE ON workspace_revision BEGIN SELECT RAISE(ABORT,'workspace revision retained'); END;
