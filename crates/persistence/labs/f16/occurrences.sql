-- F16 SQL experiment ONLY, not a production migration. Run in a disposable DB.
-- Scope is an opaque canonical ID supplied by the host; not authentication.
CREATE TABLE scheduled_occurrence (
    scope_id TEXT NOT NULL CHECK (length(scope_id) BETWEEN 1 AND 128),
    job_id TEXT NOT NULL CHECK (length(job_id) BETWEEN 1 AND 128),
    due_ms INTEGER NOT NULL CHECK (due_ms >= 0),
    revision BLOB NOT NULL CHECK (length(revision) = 32),
    state TEXT NOT NULL CHECK (state IN ('pending','claimed','running','cancel_requested','unknown','succeeded','failed','skipped','cancelled','expired')),
    attempt INTEGER NOT NULL DEFAULT 0 CHECK (attempt BETWEEN 0 AND 16),
    max_attempts INTEGER NOT NULL CHECK (max_attempts BETWEEN 1 AND 16 AND attempt <= max_attempts),
    ready_ms INTEGER NOT NULL CHECK (ready_ms >= due_ms),
    expires_ms INTEGER NOT NULL CHECK (expires_ms > due_ms),
    worker TEXT CHECK (worker IS NULL OR length(worker) BETWEEN 1 AND 128),
    lease_until_ms INTEGER CHECK (lease_until_ms IS NULL OR lease_until_ms >= 0),
    PRIMARY KEY (scope_id, job_id, due_ms),
    CHECK ((state IN ('claimed','running','cancel_requested','unknown') AND worker IS NOT NULL AND lease_until_ms IS NOT NULL AND attempt > 0)
        OR (state NOT IN ('claimed','running','cancel_requested','unknown') AND worker IS NULL AND lease_until_ms IS NULL))
) STRICT;
-- Uncertain runs retain their slots. No claim may replace them after restart.
CREATE UNIQUE INDEX one_active_job ON scheduled_occurrence(scope_id, job_id)
    WHERE state IN ('claimed','running','cancel_requested','unknown');
CREATE UNIQUE INDEX one_active_worker ON scheduled_occurrence(scope_id, worker)
    WHERE state IN ('claimed','running','cancel_requested','unknown');
CREATE INDEX pending_wakeup ON scheduled_occurrence(scope_id, ready_ms) WHERE state = 'pending';
