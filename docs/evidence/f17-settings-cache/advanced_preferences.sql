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
 (key='compaction' AND value IN ('native','manual','percent75','percent85','absolute400k')) OR
 (key='context_tokens' AND value=CAST(CAST(value AS INTEGER) AS TEXT) AND CAST(value AS INTEGER) BETWEEN 128 AND 131072) OR
 (key='max_output_tokens' AND value=CAST(CAST(value AS INTEGER) AS TEXT) AND CAST(value AS INTEGER) BETWEEN 1 AND 8192) OR
 (key='context_margin_tokens' AND value=CAST(CAST(value AS INTEGER) AS TEXT) AND CAST(value AS INTEGER) BETWEEN 0 AND 131071) OR
 (key='threads' AND value=CAST(CAST(value AS INTEGER) AS TEXT) AND CAST(value AS INTEGER) BETWEEN 1 AND 256) OR
 (key='gpu_layers' AND value=CAST(CAST(value AS INTEGER) AS TEXT) AND CAST(value AS INTEGER) BETWEEN 0 AND 1024) OR
 (key='startup_timeout_ms' AND value=CAST(CAST(value AS INTEGER) AS TEXT) AND CAST(value AS INTEGER) BETWEEN 1 AND 1800000) OR
 (key='generation_timeout_ms' AND value=CAST(CAST(value AS INTEGER) AS TEXT) AND CAST(value AS INTEGER) BETWEEN 1 AND 1800000) OR
 (key='temperature_milli' AND value=CAST(CAST(value AS INTEGER) AS TEXT) AND CAST(value AS INTEGER) BETWEEN 0 AND 2000) OR
 (key='top_p_milli' AND value=CAST(CAST(value AS INTEGER) AS TEXT) AND CAST(value AS INTEGER) BETWEEN 1 AND 1000) OR
 (key='top_k' AND value=CAST(CAST(value AS INTEGER) AS TEXT) AND CAST(value AS INTEGER) BETWEEN 0 AND 1024) OR
 (key='seed' AND value=CAST(CAST(value AS INTEGER) AS TEXT) AND CAST(value AS INTEGER) BETWEEN 0 AND 2147483647) OR
 (key='agent_model_steps' AND value=CAST(CAST(value AS INTEGER) AS TEXT) AND CAST(value AS INTEGER) BETWEEN 1 AND 1024) OR
 (key='agent_tool_calls' AND value=CAST(CAST(value AS INTEGER) AS TEXT) AND CAST(value AS INTEGER) BETWEEN 1 AND 1024) OR
 (key='agent_total_tokens' AND value=CAST(CAST(value AS INTEGER) AS TEXT) AND CAST(value AS INTEGER) BETWEEN 1 AND 1000000000) OR
 (key='agent_deadline_ms' AND value=CAST(CAST(value AS INTEGER) AS TEXT) AND CAST(value AS INTEGER) BETWEEN 1 AND 86400000) OR
 (key='agent_repeats' AND value=CAST(CAST(value AS INTEGER) AS TEXT) AND CAST(value AS INTEGER) BETWEEN 1 AND 32) OR
 (key='parallel_children' AND value=CAST(CAST(value AS INTEGER) AS TEXT) AND CAST(value AS INTEGER) BETWEEN 1 AND 2) OR
 (key='parallel_jobs' AND value=CAST(CAST(value AS INTEGER) AS TEXT) AND CAST(value AS INTEGER) BETWEEN 1 AND 16) OR
 (key='continue_jobs_on_close' AND value IN ('true','false')) OR
 (key='show_usage' AND value IN ('true','false'))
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
