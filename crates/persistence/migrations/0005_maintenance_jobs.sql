-- Explicit, offline, fixed local maintenance task. No executable/argv/payload.
CREATE TABLE maintenance_job (
    job_id TEXT PRIMARY KEY NOT NULL CHECK (length(job_id) BETWEEN 1 AND 128 AND job_id NOT GLOB '*[^a-zA-Z0-9_-]*'),
    kind TEXT NOT NULL CHECK (kind = 'integrity_check'),
    state TEXT NOT NULL CHECK (state IN ('queued','running','passed','failed','cancelled','unknown')),
    created_ms INTEGER NOT NULL CHECK (created_ms >= 0),
    updated_ms INTEGER NOT NULL CHECK (updated_ms >= created_ms),
    started_ms INTEGER CHECK (started_ms >= created_ms AND started_ms <= updated_ms),
    CHECK ((state IN ('queued','cancelled') AND started_ms IS NULL)
        OR (state IN ('running','passed','failed','unknown') AND started_ms IS NOT NULL))
) STRICT;
-- At most one in-flight maintenance check per database, even if a caller
-- accidentally tries to start a second one. No automatic retry of an ID.
CREATE UNIQUE INDEX maintenance_single_active ON maintenance_job(kind) WHERE state='running';
