-- Integration fragment: assign migration number only after PR #1 schema is merged.
-- Do not run ad hoc on user databases; integrate backup/restore/integrity allowlists.
CREATE TABLE owner_advanced_preference(
 owner_id TEXT NOT NULL,scope_kind INTEGER NOT NULL CHECK(scope_kind BETWEEN 0 AND 3),
 scope_id TEXT NOT NULL,key TEXT NOT NULL,value TEXT NOT NULL,
 PRIMARY KEY(owner_id,scope_kind,scope_id,key),
 CHECK(
 (key='density' AND value IN ('compact','comfortable')) OR
 (key IN ('reduced_motion','high_contrast','show_line_numbers','wrap_lines') AND value IN ('true','false')) OR
 (key='editor_font_percent' AND value=CAST(CAST(value AS INTEGER) AS TEXT) AND CAST(value AS INTEGER) BETWEEN 50 AND 200) OR
 (key='compaction' AND value IN ('native','manual','percent75','percent85','absolute400k'))
 )
) STRICT;
CREATE TRIGGER owner_advanced_preference_insert_guard BEFORE INSERT ON owner_advanced_preference
WHEN NOT EXISTS (SELECT 1 FROM owner_preference_scope s JOIN local_owner l USING(owner_id)
 WHERE s.owner_id=NEW.owner_id AND s.kind=NEW.scope_kind AND s.id=NEW.scope_id AND s.live=1)
BEGIN SELECT RAISE(ABORT,'advanced preference scope unavailable'); END;
CREATE TRIGGER owner_advanced_preference_update_guard BEFORE UPDATE ON owner_advanced_preference
WHEN NEW.owner_id<>OLD.owner_id OR NEW.scope_kind<>OLD.scope_kind OR NEW.scope_id<>OLD.scope_id OR NEW.key<>OLD.key
 OR NOT EXISTS (SELECT 1 FROM owner_preference_scope s JOIN local_owner l USING(owner_id)
 WHERE s.owner_id=NEW.owner_id AND s.kind=NEW.scope_kind AND s.id=NEW.scope_id AND s.live=1)
BEGIN SELECT RAISE(ABORT,'advanced preference scope unavailable'); END;
