-- Pending coordinated migration: do not run independently or assign user_version.
CREATE TABLE structured_archive (
 owner_id TEXT NOT NULL,
 conversation_id TEXT NOT NULL,
 run_id TEXT NOT NULL,
 workspace_id TEXT NOT NULL,
 project_id TEXT,
 generation INTEGER NOT NULL CHECK(generation>0),
 digest BLOB NOT NULL CHECK(length(digest)=32),
 payload BLOB NOT NULL CHECK(length(payload) BETWEEN 1 AND 16777216),
 updated_ms INTEGER NOT NULL CHECK(updated_ms>=0),
 PRIMARY KEY(owner_id,run_id),
 FOREIGN KEY(owner_id,conversation_id) REFERENCES conversation(owner_id,conversation_id),
 FOREIGN KEY(owner_id,run_id) REFERENCES run_session(owner_id,run_id),
 FOREIGN KEY(owner_id,workspace_id) REFERENCES owner_workspace(owner_id,workspace_id),
 FOREIGN KEY(owner_id,project_id) REFERENCES owner_project(owner_id,project_id)
) STRICT;
CREATE INDEX structured_archive_chat ON structured_archive(owner_id,conversation_id,run_id);
CREATE TRIGGER structured_archive_birth BEFORE INSERT ON structured_archive
WHEN NEW.generation<>1 OR NOT EXISTS (
 SELECT 1 FROM run_session b JOIN conversation_session s USING(owner_id,session_id)
 JOIN conversation c USING(owner_id,conversation_id)
 JOIN run r USING(owner_id,run_id)
 JOIN owner_workspace w ON w.owner_id=b.owner_id AND w.workspace_id=NEW.workspace_id
 LEFT JOIN conversation_project cp ON cp.owner_id=c.owner_id AND cp.conversation_id=c.conversation_id
 LEFT JOIN owner_project p ON p.owner_id=cp.owner_id AND p.project_id=cp.project_id
 WHERE b.owner_id=NEW.owner_id AND b.run_id=NEW.run_id AND c.conversation_id=NEW.conversation_id
 AND c.deleted_ms IS NULL AND NEW.updated_ms>=r.created_ms
 AND cp.project_id IS NEW.project_id AND (cp.project_id IS NULL OR p.workspace_id=NEW.workspace_id)
)
BEGIN SELECT RAISE(ABORT,'structured history unavailable'); END;
CREATE TRIGGER structured_archive_revision BEFORE UPDATE ON structured_archive
WHEN NEW.owner_id<>OLD.owner_id OR NEW.conversation_id<>OLD.conversation_id
 OR NEW.run_id<>OLD.run_id OR NEW.workspace_id<>OLD.workspace_id
 OR NEW.project_id IS NOT OLD.project_id OR NEW.generation<>OLD.generation+1
 OR NEW.updated_ms<OLD.updated_ms
 OR NOT EXISTS (SELECT 1 FROM conversation c WHERE c.owner_id=OLD.owner_id AND c.conversation_id=OLD.conversation_id AND c.deleted_ms IS NULL)
BEGIN SELECT RAISE(ABORT,'structured history revision unavailable'); END;
CREATE TRIGGER structured_archive_delete_guard BEFORE DELETE ON structured_archive
WHEN NOT EXISTS (SELECT 1 FROM conversation c WHERE c.owner_id=OLD.owner_id AND c.conversation_id=OLD.conversation_id AND c.deleted_ms IS NOT NULL)
BEGIN SELECT RAISE(ABORT,'structured history deletion requires tombstone'); END;
CREATE TRIGGER structured_archive_tombstone AFTER UPDATE OF deleted_ms ON conversation
WHEN NEW.deleted_ms IS NOT NULL
BEGIN DELETE FROM structured_archive WHERE owner_id=NEW.owner_id AND conversation_id=NEW.conversation_id; END;
