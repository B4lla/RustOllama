-- One explicitly scheduled internal check; no recurring jobs, payload or grant.
-- The immutable window is retained even after cancellation/expiration.
CREATE TABLE maintenance_window (
    job_id TEXT PRIMARY KEY NOT NULL REFERENCES maintenance_job(job_id),
    not_before_ms INTEGER NOT NULL CHECK (not_before_ms >= 0),
    expires_ms INTEGER NOT NULL CHECK (expires_ms > not_before_ms)
) STRICT;
CREATE INDEX maintenance_window_start ON maintenance_window(not_before_ms, job_id);
CREATE INDEX maintenance_window_expiry ON maintenance_window(expires_ms, job_id);
CREATE TRIGGER maintenance_window_birth BEFORE INSERT ON maintenance_window
WHEN NOT EXISTS (SELECT 1 FROM maintenance_job j WHERE j.job_id=NEW.job_id
    AND j.state='queued' AND j.created_ms<=NEW.not_before_ms)
BEGIN SELECT RAISE(ABORT,'invalid maintenance window'); END;
CREATE TRIGGER maintenance_window_no_update BEFORE UPDATE ON maintenance_window
BEGIN SELECT RAISE(ABORT,'maintenance window immutable'); END;
CREATE TRIGGER maintenance_window_no_delete BEFORE DELETE ON maintenance_window
BEGIN SELECT RAISE(ABORT,'maintenance window retained'); END;
CREATE TRIGGER maintenance_window_claim_guard BEFORE UPDATE ON maintenance_job
WHEN NEW.state='running' AND EXISTS (SELECT 1 FROM maintenance_window w WHERE w.job_id=NEW.job_id
    AND (NEW.started_ms<w.not_before_ms OR NEW.started_ms>=w.expires_ms))
BEGIN SELECT RAISE(ABORT,'outside maintenance window'); END;
