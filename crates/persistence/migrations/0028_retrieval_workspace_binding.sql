-- F09: bind physically indexed sources to exact workspace identity.
-- Historical v20 sources remain metadata only; reindex rather than guessing.
CREATE TABLE retrieval_workspace_binding (
 owner_id TEXT NOT NULL, scope_kind INTEGER NOT NULL CHECK(scope_kind BETWEEN 1 AND 3), scope_id TEXT NOT NULL,
 source_id TEXT NOT NULL, revision_no INTEGER NOT NULL,
 workspace_id TEXT NOT NULL, workspace_revision_id TEXT NOT NULL,
 PRIMARY KEY(owner_id,scope_kind,scope_id,source_id,revision_no),
 FOREIGN KEY(owner_id,scope_kind,scope_id,source_id,revision_no)
 REFERENCES retrieval_source_seal(owner_id,scope_kind,scope_id,source_id,revision_no),
 FOREIGN KEY(owner_id,workspace_id,workspace_revision_id)
 REFERENCES workspace_revision(owner_id,workspace_id,revision_id)
) STRICT;
CREATE TRIGGER retrieval_workspace_binding_birth BEFORE INSERT ON retrieval_workspace_binding
WHEN EXISTS(SELECT 1 FROM retrieval_workspace_binding b WHERE b.owner_id=NEW.owner_id AND b.scope_kind=NEW.scope_kind AND b.scope_id=NEW.scope_id AND b.source_id=NEW.source_id AND b.revision_no=NEW.revision_no)
 OR NOT EXISTS(
 SELECT 1 FROM retrieval_current_source c
 JOIN owner_preference_scope s ON s.owner_id=c.owner_id AND s.kind=c.scope_kind AND s.id=c.scope_id
 JOIN workspace_revision w ON w.owner_id=s.owner_id AND w.workspace_id=s.workspace_id
 JOIN retrieval_source_revision r ON r.owner_id=c.owner_id AND r.scope_kind=c.scope_kind AND r.scope_id=c.scope_id AND r.source_id=c.source_id AND r.revision_no=c.revision_no
 WHERE c.owner_id=NEW.owner_id AND c.scope_kind=NEW.scope_kind AND c.scope_id=NEW.scope_id
 AND c.source_id=NEW.source_id AND c.revision_no=NEW.revision_no AND s.live=1
 AND w.workspace_id=NEW.workspace_id AND w.revision_id=NEW.workspace_revision_id
 AND w.manifest_hash=c.workspace_revision_hash AND w.created_ms<=r.created_ms
 AND NOT EXISTS(SELECT 1 FROM workspace_revision n WHERE n.owner_id=w.owner_id AND n.workspace_id=w.workspace_id
 AND (n.epoch>w.epoch OR (n.epoch=w.epoch AND n.seq>w.seq))))
BEGIN SELECT RAISE(ABORT,'retrieval workspace unavailable'); END;
CREATE TRIGGER retrieval_workspace_binding_no_update BEFORE UPDATE ON retrieval_workspace_binding
BEGIN SELECT RAISE(ABORT,'retrieval workspace binding immutable'); END;
CREATE TRIGGER retrieval_workspace_binding_no_delete BEFORE DELETE ON retrieval_workspace_binding
BEGIN SELECT RAISE(ABORT,'retrieval workspace binding retained'); END;
CREATE VIEW retrieval_bound_current_source AS
 SELECT c.owner_id,c.scope_kind,c.scope_id,c.source_id,c.revision_no,c.source_hash,c.workspace_revision_hash,c.bytes,
 b.workspace_id,b.workspace_revision_id
 FROM retrieval_current_source c JOIN retrieval_workspace_binding b USING(owner_id,scope_kind,scope_id,source_id,revision_no)
 JOIN owner_preference_scope s ON s.owner_id=c.owner_id AND s.kind=c.scope_kind AND s.id=c.scope_id AND s.workspace_id=b.workspace_id AND s.live=1
 JOIN workspace_revision w ON w.owner_id=b.owner_id AND w.workspace_id=b.workspace_id AND w.revision_id=b.workspace_revision_id AND w.manifest_hash=c.workspace_revision_hash
 WHERE NOT EXISTS(SELECT 1 FROM workspace_revision n WHERE n.owner_id=w.owner_id AND n.workspace_id=w.workspace_id
 AND (n.epoch>w.epoch OR (n.epoch=w.epoch AND n.seq>w.seq)));
