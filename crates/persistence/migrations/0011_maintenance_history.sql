-- A fixed job is single-attempt, with at most three recorded states. Existing
-- jobs get a baseline snapshot, not an invented pre-upgrade event history.
CREATE TABLE maintenance_history (
    job_id TEXT NOT NULL REFERENCES maintenance_job(job_id),
    seq INTEGER NOT NULL CHECK (seq BETWEEN 1 AND 3),
    source TEXT NOT NULL CHECK (source IN ('legacy_snapshot','queued','transition')),
    state TEXT NOT NULL CHECK (state IN ('queued','running','passed','failed','cancelled','unknown')),
    recorded_ms INTEGER NOT NULL CHECK (recorded_ms >= 0),
    started_ms INTEGER CHECK (started_ms BETWEEN 0 AND recorded_ms),
    PRIMARY KEY (job_id,seq),
    CHECK ((state IN ('queued','cancelled')) = (started_ms IS NULL)),
    CHECK ((seq=1 AND (source='legacy_snapshot' OR (source='queued' AND state='queued'))) OR
           (seq>1 AND source='transition'))
) STRICT;
INSERT INTO maintenance_history(job_id,seq,source,state,recorded_ms,started_ms)
SELECT job_id,1,'legacy_snapshot',state,updated_ms,started_ms FROM maintenance_job;

CREATE TRIGGER maintenance_job_insert_guard BEFORE INSERT ON maintenance_job
WHEN NEW.state<>'queued' OR NEW.started_ms IS NOT NULL
     OR NEW.created_ms<>NEW.updated_ms
BEGIN SELECT RAISE(ABORT,'invalid initial maintenance state'); END;
CREATE TRIGGER maintenance_job_record_insert AFTER INSERT ON maintenance_job
BEGIN
    INSERT INTO maintenance_history VALUES(NEW.job_id,1,'queued',NEW.state,NEW.updated_ms,NEW.started_ms);
END;
CREATE TRIGGER maintenance_job_transition_guard BEFORE UPDATE ON maintenance_job
WHEN NEW.job_id<>OLD.job_id OR NEW.kind<>OLD.kind OR NEW.created_ms<>OLD.created_ms
     OR EXISTS(SELECT 1 FROM maintenance_history_invalid WHERE job_id=OLD.job_id)
     OR NEW.updated_ms<OLD.updated_ms
     OR NOT ((OLD.state='queued' AND NEW.state='running' AND NEW.started_ms IS NEW.updated_ms)
         OR (OLD.state='queued' AND NEW.state='cancelled' AND NEW.started_ms IS NULL)
         OR (OLD.state='running' AND NEW.state IN ('passed','failed','unknown') AND NEW.started_ms IS OLD.started_ms))
BEGIN SELECT RAISE(ABORT,'invalid maintenance transition'); END;
CREATE TRIGGER maintenance_job_record_update AFTER UPDATE ON maintenance_job
BEGIN
    INSERT INTO maintenance_history(job_id,seq,source,state,recorded_ms,started_ms)
    SELECT NEW.job_id,coalesce(max(seq),0)+1,'transition',NEW.state,NEW.updated_ms,NEW.started_ms
    FROM maintenance_history WHERE job_id=OLD.job_id;
END;
CREATE TRIGGER maintenance_job_delete_guard BEFORE DELETE ON maintenance_job
BEGIN SELECT RAISE(ABORT,'maintenance identity retained'); END;
CREATE TRIGGER maintenance_history_update_guard BEFORE UPDATE ON maintenance_history
BEGIN SELECT RAISE(ABORT,'maintenance history append only'); END;
CREATE TRIGGER maintenance_history_delete_guard BEFORE DELETE ON maintenance_history
BEGIN SELECT RAISE(ABORT,'maintenance history append only'); END;

-- Semantic consistency, not a cryptographic ledger. The recorded timestamp
-- is the projection timestamp (restore intentionally retains the old time).
CREATE VIEW maintenance_history_invalid AS
SELECT j.job_id FROM maintenance_job j
WHERE NOT EXISTS (
    SELECT 1 FROM maintenance_history h WHERE h.job_id=j.job_id AND h.seq=1
) OR NOT EXISTS (
    SELECT 1 FROM maintenance_history h WHERE h.job_id=j.job_id
    AND h.seq=(SELECT max(seq) FROM maintenance_history WHERE job_id=j.job_id)
    AND h.state=j.state AND h.recorded_ms=j.updated_ms AND h.started_ms IS j.started_ms
) OR EXISTS (
    SELECT 1 FROM maintenance_history h
    LEFT JOIN maintenance_history p ON p.job_id=h.job_id AND p.seq=h.seq-1
    WHERE h.job_id=j.job_id AND (
        h.recorded_ms<j.created_ms OR (h.started_ms IS NOT NULL AND h.started_ms<j.created_ms)
        OR (h.seq=1 AND h.source='queued' AND h.recorded_ms<>j.created_ms)
        OR (h.seq>1 AND (p.seq IS NULL OR h.recorded_ms<p.recorded_ms OR NOT (
            (p.state='queued' AND h.state='running' AND h.started_ms IS h.recorded_ms)
            OR (p.state='queued' AND h.state='cancelled' AND h.started_ms IS NULL)
            OR (p.state='running' AND h.state IN ('passed','failed','unknown') AND h.started_ms IS p.started_ms)
        )))
    )
);
