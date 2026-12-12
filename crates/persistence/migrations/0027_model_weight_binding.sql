-- F03: exact immutable retention of physically imported model weights.
-- Existing model_revision rows remain unbound until explicitly verified.
CREATE TABLE model_weight_binding (
 owner_id TEXT NOT NULL, model_id TEXT NOT NULL, revision_no INTEGER NOT NULL,
 scope_kind INTEGER NOT NULL DEFAULT 0 CHECK(scope_kind=0),
 scope_id TEXT NOT NULL DEFAULT 'global' CHECK(scope_id='global'),
 namespace TEXT NOT NULL DEFAULT 'model' CHECK(namespace='model'),
 weights_ref TEXT NOT NULL, weights_hash BLOB NOT NULL CHECK(length(weights_hash)=32),
 weights_bytes INTEGER NOT NULL CHECK(weights_bytes>=25),
 bound_ms INTEGER NOT NULL CHECK(bound_ms>=0),
 PRIMARY KEY(owner_id,model_id,revision_no),
 FOREIGN KEY(owner_id,model_id,revision_no) REFERENCES model_revision(owner_id,model_id,revision_no),
 FOREIGN KEY(owner_id,scope_kind,scope_id,namespace,weights_ref,weights_hash)
 REFERENCES cas_ref(owner_id,scope_kind,scope_id,namespace,object_id,blob_hash)
) STRICT;
CREATE INDEX model_weight_binding_ref ON model_weight_binding(owner_id,scope_kind,scope_id,namespace,weights_ref,weights_hash);
CREATE TRIGGER model_weight_binding_birth BEFORE INSERT ON model_weight_binding
WHEN EXISTS(SELECT 1 FROM model_weight_binding WHERE owner_id=NEW.owner_id AND model_id=NEW.model_id AND revision_no=NEW.revision_no)
 OR NOT EXISTS(
 SELECT 1 FROM model_revision m JOIN cas_ref r ON r.owner_id=m.owner_id
 JOIN cas_blob b ON b.hash=r.blob_hash
 WHERE m.owner_id=NEW.owner_id AND m.model_id=NEW.model_id AND m.revision_no=NEW.revision_no
 AND m.manifest_ref<>NEW.weights_ref AND m.created_ms<=NEW.bound_ms
 AND r.scope_kind=0 AND r.scope_id='global' AND r.namespace='model'
 AND r.object_id=NEW.weights_ref AND r.blob_hash=NEW.weights_hash
 AND r.deleted_ms IS NULL AND r.created_ms<=NEW.bound_ms AND b.bytes=NEW.weights_bytes)
BEGIN SELECT RAISE(ABORT,'model weights unavailable'); END;
CREATE TRIGGER model_weight_binding_no_update BEFORE UPDATE ON model_weight_binding
BEGIN SELECT RAISE(ABORT,'model weight binding immutable'); END;
CREATE TRIGGER model_weight_binding_no_delete BEFORE DELETE ON model_weight_binding
BEGIN SELECT RAISE(ABORT,'model weight binding retained'); END;
-- Also refuse tombstone with foreign_keys accidentally disabled. Pin remains
-- a separate user preference, never an escape from durable retention.
CREATE TRIGGER model_weight_binding_retain_ref BEFORE UPDATE ON cas_ref
WHEN (NEW.blob_hash IS NOT OLD.blob_hash OR NEW.deleted_ms IS NOT NULL)
 AND EXISTS(SELECT 1 FROM model_weight_binding w WHERE w.owner_id=OLD.owner_id
 AND w.scope_kind=OLD.scope_kind AND w.scope_id=OLD.scope_id AND w.namespace=OLD.namespace
 AND w.weights_ref=OLD.object_id AND w.weights_hash=OLD.blob_hash)
BEGIN SELECT RAISE(ABORT,'model weights retained'); END;
