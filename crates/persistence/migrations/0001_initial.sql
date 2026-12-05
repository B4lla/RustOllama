-- F01 schema. Executed inside a transaction by the migration runner.
CREATE TABLE scope (
    kind INTEGER NOT NULL CHECK (kind BETWEEN 0 AND 3),
    id TEXT NOT NULL CHECK (length(id) BETWEEN 1 AND 128 AND id NOT GLOB '*[^a-zA-Z0-9_-]*'),
    parent_kind INTEGER,
    parent_id TEXT,
    PRIMARY KEY (kind, id),
    FOREIGN KEY (parent_kind, parent_id) REFERENCES scope(kind, id),
    CHECK ((kind = 0 AND id = 'global' AND parent_kind IS NULL AND parent_id IS NULL)
        OR (kind > 0 AND parent_kind IS NOT NULL AND parent_kind = kind - 1 AND parent_id IS NOT NULL))
) STRICT;
INSERT INTO scope(kind, id) VALUES (0, 'global');

-- Only plan-defined non-secret preferences. Absent means inherit, not empty/default.
CREATE TABLE setting (
    scope_kind INTEGER NOT NULL,
    scope_id TEXT NOT NULL,
    key TEXT NOT NULL,
    value TEXT NOT NULL,
    PRIMARY KEY (scope_kind, scope_id, key),
    FOREIGN KEY (scope_kind, scope_id) REFERENCES scope(kind, id),
    CHECK ((key = 'theme' AND value IN ('system', 'light', 'dark'))
        OR (key = 'language' AND value IN ('en', 'es')))
) STRICT;

CREATE TABLE run (
    owner_id TEXT NOT NULL CHECK (length(owner_id) BETWEEN 1 AND 128 AND owner_id NOT GLOB '*[^a-zA-Z0-9_-]*'),
    run_id TEXT NOT NULL CHECK (length(run_id) BETWEEN 1 AND 128 AND run_id NOT GLOB '*[^a-zA-Z0-9_-]*'),
    correlation_id TEXT NOT NULL CHECK (length(correlation_id) BETWEEN 1 AND 128 AND correlation_id NOT GLOB '*[^a-zA-Z0-9_-]*'),
    created_ms INTEGER NOT NULL CHECK (created_ms >= 0),
    last_ms INTEGER NOT NULL CHECK (last_ms >= created_ms),
    last_seq INTEGER NOT NULL CHECK (last_seq > 0),
    state TEXT NOT NULL CHECK (state IN ('queued','preparing','model','tool_request','approval','running_tool','completed','failed','cancelled','interrupted')),
    PRIMARY KEY (owner_id, run_id)
) STRICT;
CREATE TABLE run_event (
    owner_id TEXT NOT NULL,
    run_id TEXT NOT NULL,
    seq INTEGER NOT NULL CHECK (seq > 0),
    timestamp_ms INTEGER NOT NULL CHECK (timestamp_ms >= 0),
    version_major INTEGER NOT NULL CHECK (version_major = 1),
    version_minor INTEGER NOT NULL CHECK (version_minor = 0),
    origin TEXT NOT NULL CHECK (origin IN ('local', 'remote_node', 'external_provider')),
    state TEXT NOT NULL CHECK (state IN ('queued','preparing','model','tool_request','approval','running_tool','completed','failed','cancelled','interrupted')),
    PRIMARY KEY (owner_id, run_id, seq),
    FOREIGN KEY (owner_id, run_id) REFERENCES run(owner_id, run_id)
) STRICT;
CREATE INDEX active_runs ON run(state) WHERE state IN ('preparing','model','tool_request','approval','running_tool');
