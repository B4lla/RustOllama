-- Typed non-secret preferences; legacy scope/setting and product policy remain separate.
CREATE VIEW owner_preference_scope AS
 SELECT owner_id,0 AS kind,'global' AS id,NULL AS workspace_id,NULL AS project_id,1 AS live FROM local_owner
 UNION ALL SELECT owner_id,1,workspace_id,workspace_id,NULL,retired=0 FROM owner_workspace
 UNION ALL SELECT p.owner_id,2,p.project_id,p.workspace_id,p.project_id,p.retired=0 AND w.retired=0
 FROM owner_project p JOIN owner_workspace w USING(owner_id,workspace_id)
 UNION ALL SELECT s.owner_id,3,s.session_id,p.workspace_id,p.project_id,
 s.closed_ms IS NULL AND c.deleted_ms IS NULL AND (b.project_id IS NULL OR (p.retired=0 AND w.retired=0))
 FROM conversation_session s JOIN conversation c USING(owner_id,conversation_id)
 LEFT JOIN conversation_project b USING(owner_id,conversation_id)
 LEFT JOIN owner_project p ON p.owner_id=b.owner_id AND p.project_id=b.project_id
 LEFT JOIN owner_workspace w ON w.owner_id=p.owner_id AND w.workspace_id=p.workspace_id;
CREATE TABLE owner_preference (
 owner_id TEXT NOT NULL,
 scope_kind INTEGER NOT NULL CHECK(scope_kind BETWEEN 0 AND 3),
 scope_id TEXT NOT NULL,
 key TEXT NOT NULL,
 value TEXT NOT NULL,
 PRIMARY KEY(owner_id,scope_kind,scope_id,key),
 CHECK((key='theme' AND value IN ('system','light','dark')) OR (key='language' AND value IN ('en','es')))
) STRICT;
CREATE TRIGGER owner_preference_insert_guard BEFORE INSERT ON owner_preference
WHEN NOT EXISTS (SELECT 1 FROM owner_preference_scope s JOIN local_owner l USING(owner_id)
 WHERE s.owner_id=NEW.owner_id AND s.kind=NEW.scope_kind AND s.id=NEW.scope_id AND s.live=1)
BEGIN SELECT RAISE(ABORT,'preference scope unavailable'); END;
CREATE TRIGGER owner_preference_update_guard BEFORE UPDATE ON owner_preference
WHEN NEW.owner_id<>OLD.owner_id OR NEW.scope_kind<>OLD.scope_kind OR NEW.scope_id<>OLD.scope_id OR NEW.key<>OLD.key
 OR NOT EXISTS (SELECT 1 FROM owner_preference_scope s JOIN local_owner l USING(owner_id)
 WHERE s.owner_id=NEW.owner_id AND s.kind=NEW.scope_kind AND s.id=NEW.scope_id AND s.live=1)
BEGIN SELECT RAISE(ABORT,'preference scope unavailable'); END;
