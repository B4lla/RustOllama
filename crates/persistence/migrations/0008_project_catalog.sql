-- Offline logical catalog. IDs are not paths, permissions or authentication.
CREATE TABLE owner_workspace (
 owner_id TEXT NOT NULL CHECK(length(owner_id) BETWEEN 1 AND 128 AND owner_id NOT GLOB '*[^a-zA-Z0-9_-]*'),
 workspace_id TEXT NOT NULL CHECK(length(workspace_id) BETWEEN 1 AND 128 AND workspace_id NOT GLOB '*[^a-zA-Z0-9_-]*'),
 retired INTEGER NOT NULL DEFAULT 0 CHECK(retired IN (0,1)),
 PRIMARY KEY(owner_id,workspace_id)
) STRICT;
CREATE TABLE owner_project (
 owner_id TEXT NOT NULL,
 project_id TEXT NOT NULL CHECK(length(project_id) BETWEEN 1 AND 128 AND project_id NOT GLOB '*[^a-zA-Z0-9_-]*'),
 workspace_id TEXT NOT NULL,
 retired INTEGER NOT NULL DEFAULT 0 CHECK(retired IN (0,1)),
 PRIMARY KEY(owner_id,project_id),
 FOREIGN KEY(owner_id,workspace_id) REFERENCES owner_workspace(owner_id,workspace_id)
) STRICT;
CREATE INDEX owner_project_parent ON owner_project(owner_id,workspace_id,retired);
CREATE TABLE conversation_project (
 owner_id TEXT NOT NULL,
 conversation_id TEXT NOT NULL,
 project_id TEXT NOT NULL,
 PRIMARY KEY(owner_id,conversation_id),
 FOREIGN KEY(owner_id,conversation_id) REFERENCES conversation(owner_id,conversation_id),
 FOREIGN KEY(owner_id,project_id) REFERENCES owner_project(owner_id,project_id)
) STRICT;
CREATE INDEX conversation_project_parent ON conversation_project(owner_id,project_id,conversation_id);
CREATE TRIGGER workspace_new_live BEFORE INSERT ON owner_workspace WHEN NEW.retired<>0 OR EXISTS (SELECT 1 FROM owner_workspace WHERE owner_id=NEW.owner_id AND workspace_id=NEW.workspace_id)
BEGIN SELECT RAISE(ABORT,'workspace must start live'); END;
CREATE TRIGGER project_new_live BEFORE INSERT ON owner_project WHEN NEW.retired<>0 OR EXISTS (SELECT 1 FROM owner_project WHERE owner_id=NEW.owner_id AND project_id=NEW.project_id) OR NOT EXISTS (
 SELECT 1 FROM owner_workspace w WHERE w.owner_id=NEW.owner_id AND w.workspace_id=NEW.workspace_id AND w.retired=0)
BEGIN SELECT RAISE(ABORT,'workspace unavailable'); END;
CREATE TRIGGER workspace_retire_only BEFORE UPDATE ON owner_workspace WHEN OLD.retired<>0 OR NEW.retired<>1
 OR NEW.owner_id<>OLD.owner_id OR NEW.workspace_id<>OLD.workspace_id OR EXISTS (
 SELECT 1 FROM owner_project p WHERE p.owner_id=OLD.owner_id AND p.workspace_id=OLD.workspace_id AND p.retired=0)
BEGIN SELECT RAISE(ABORT,'workspace transition unavailable'); END;
CREATE TRIGGER project_retire_only BEFORE UPDATE ON owner_project WHEN OLD.retired<>0 OR NEW.retired<>1
 OR NEW.owner_id<>OLD.owner_id OR NEW.project_id<>OLD.project_id OR NEW.workspace_id<>OLD.workspace_id OR EXISTS (
 SELECT 1 FROM conversation_project b JOIN conversation c USING(owner_id,conversation_id)
 WHERE b.owner_id=OLD.owner_id AND b.project_id=OLD.project_id AND c.deleted_ms IS NULL)
BEGIN SELECT RAISE(ABORT,'project transition unavailable'); END;
CREATE TRIGGER project_bind_live BEFORE INSERT ON conversation_project WHEN EXISTS (
 SELECT 1 FROM conversation_project WHERE owner_id=NEW.owner_id AND conversation_id=NEW.conversation_id) OR NOT EXISTS (
 SELECT 1 FROM conversation c JOIN owner_project p ON p.owner_id=c.owner_id
 JOIN owner_workspace w ON w.owner_id=p.owner_id AND w.workspace_id=p.workspace_id
 WHERE c.owner_id=NEW.owner_id AND c.conversation_id=NEW.conversation_id AND c.deleted_ms IS NULL
 AND p.project_id=NEW.project_id AND p.retired=0 AND w.retired=0)
 OR EXISTS (SELECT 1 FROM conversation_session s WHERE s.owner_id=NEW.owner_id AND s.conversation_id=NEW.conversation_id)
BEGIN SELECT RAISE(ABORT,'conversation binding unavailable'); END;
CREATE TRIGGER owner_workspace_no_delete BEFORE DELETE ON owner_workspace
BEGIN SELECT RAISE(ABORT,'catalog identity retained'); END;
CREATE TRIGGER owner_project_no_delete BEFORE DELETE ON owner_project
BEGIN SELECT RAISE(ABORT,'catalog identity retained'); END;
CREATE TRIGGER conversation_project_no_delete BEFORE DELETE ON conversation_project
BEGIN SELECT RAISE(ABORT,'catalog identity retained'); END;
CREATE TRIGGER conversation_project_no_update BEFORE UPDATE ON conversation_project
BEGIN SELECT RAISE(ABORT,'binding immutable'); END;
