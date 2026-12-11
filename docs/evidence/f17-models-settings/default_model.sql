-- Staged only. Integrate with PR #1 lifecycle, backup and integrity.
-- Requested selection metadata, not installed inventory or a lease.
CREATE TABLE owner_default_model(
 owner_id TEXT NOT NULL, scope_kind INTEGER NOT NULL CHECK(scope_kind BETWEEN 0 AND 3),
 scope_id TEXT NOT NULL, revision INTEGER NOT NULL CHECK(revision>0),
 library_id BLOB, manifest_id BLOB,
 PRIMARY KEY(owner_id,scope_kind,scope_id),
 CHECK((library_id IS NULL AND manifest_id IS NULL) OR
 (library_id IS NOT NULL AND manifest_id IS NOT NULL AND length(library_id)=32
 AND length(manifest_id)=32 AND library_id<>zeroblob(32) AND manifest_id<>zeroblob(32)))
) STRICT;
CREATE TRIGGER owner_default_model_insert_guard BEFORE INSERT ON owner_default_model
WHEN NEW.revision<>1 OR NOT EXISTS(
 SELECT 1 FROM owner_preference_scope s JOIN local_owner l USING(owner_id)
 WHERE s.owner_id=NEW.owner_id AND s.kind=NEW.scope_kind AND s.id=NEW.scope_id AND s.live=1)
 OR (NEW.library_id IS NOT NULL AND NOT EXISTS(
 SELECT 1 FROM owner_model_library m WHERE m.owner_id=NEW.owner_id AND m.library_id=NEW.library_id AND m.enabled=1))
BEGIN SELECT RAISE(ABORT,'default model unavailable'); END;
CREATE TRIGGER owner_default_model_update_guard BEFORE UPDATE ON owner_default_model
WHEN NEW.owner_id<>OLD.owner_id OR NEW.scope_kind<>OLD.scope_kind OR NEW.scope_id<>OLD.scope_id
 OR NEW.revision<>OLD.revision+1 OR NOT EXISTS(
 SELECT 1 FROM owner_preference_scope s JOIN local_owner l USING(owner_id)
 WHERE s.owner_id=NEW.owner_id AND s.kind=NEW.scope_kind AND s.id=NEW.scope_id AND s.live=1)
 OR (NEW.library_id IS NOT NULL AND NOT EXISTS(
 SELECT 1 FROM owner_model_library m WHERE m.owner_id=NEW.owner_id AND m.library_id=NEW.library_id AND m.enabled=1))
BEGIN SELECT RAISE(ABORT,'default model update unavailable'); END;
CREATE TRIGGER owner_default_model_delete_guard BEFORE DELETE ON owner_default_model
BEGIN SELECT RAISE(ABORT,'default model deletion requires owner lifecycle'); END;
