-- Existing cancellations retain NULL (unknown); never infer historical cause.
ALTER TABLE maintenance_job ADD COLUMN cancel_reason TEXT
    CHECK (cancel_reason IS NULL OR (state='cancelled' AND cancel_reason IN ('operator','window_expired','restore_quarantine')));
CREATE TRIGGER maintenance_cancel_reason_guard BEFORE UPDATE ON maintenance_job
WHEN (NEW.state='cancelled' AND NEW.cancel_reason IS NULL)
    OR (NEW.cancel_reason='window_expired' AND NOT EXISTS (
        SELECT 1 FROM maintenance_window w WHERE w.job_id=NEW.job_id AND w.expires_ms<=NEW.updated_ms))
    OR (NEW.cancel_reason='restore_quarantine' AND (
        NEW.updated_ms<>OLD.updated_ms OR EXISTS (SELECT 1 FROM maintenance_window w WHERE w.job_id=NEW.job_id)))
BEGIN SELECT RAISE(ABORT,'invalid maintenance cancellation reason'); END;
