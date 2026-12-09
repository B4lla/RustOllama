-- Isolated lab migration v1 -> v2. Run only inside the adapter transaction.
-- Current checkpoint stays authoritative. Normalized rows are a verified projection.
CREATE TABLE scheduler_lab_generation (
    generation INTEGER PRIMARY KEY CHECK(generation>0),
    source TEXT NOT NULL CHECK(source IN ('baseline','initial','transition')),
    operation TEXT NOT NULL CHECK(operation IN ('baseline','initialize','restore','register','advance','pause','claim','start','renew','reject_before_dispatch','cancel','reconcile','unspecified')),
    rejection TEXT CHECK(rejection IN ('invalid','scope','duplicate','missing','clock','state','denied','limit','stale')),
    observed_ms INTEGER NOT NULL CHECK(observed_ms>=0),
    clock_blocked INTEGER NOT NULL CHECK(clock_blocked IN (0,1)),
    digest BLOB NOT NULL CHECK(length(digest)=32)
) STRICT;
CREATE TABLE scheduler_lab_job (
    job_id TEXT PRIMARY KEY NOT NULL,
    revision TEXT NOT NULL,
    paused INTEGER NOT NULL CHECK(paused IN (0,1)),
    first_generation INTEGER NOT NULL REFERENCES scheduler_lab_generation(generation)
) STRICT, WITHOUT ROWID;
CREATE TABLE scheduler_lab_revision (
    job_id TEXT NOT NULL REFERENCES scheduler_lab_job(job_id),
    revision TEXT NOT NULL,
    configuration TEXT NOT NULL CHECK(json_valid(configuration)),
    PRIMARY KEY(job_id,revision)
) STRICT, WITHOUT ROWID;
CREATE TABLE scheduler_lab_occurrence (
    job_id TEXT NOT NULL REFERENCES scheduler_lab_job(job_id),
    due_ms INTEGER NOT NULL CHECK(due_ms>=0),
    latest_start_ms INTEGER NOT NULL CHECK(latest_start_ms>=due_ms),
    state TEXT NOT NULL CHECK(state IN ('Pending','Claimed','Running','CancelRequested','Unknown','Succeeded','Failed','Skipped','Cancelled','Expired')),
    attempt INTEGER NOT NULL CHECK(attempt BETWEEN 0 AND 16),
    record TEXT NOT NULL CHECK(json_valid(record)),
    CHECK(state NOT IN ('Claimed','Running','CancelRequested','Unknown') OR json_type(record,'$.lease.worker') IS 'text'),
    PRIMARY KEY(job_id,due_ms)
) STRICT, WITHOUT ROWID;
CREATE TABLE scheduler_lab_attempt (
    job_id TEXT NOT NULL,
    due_ms INTEGER NOT NULL,
    attempt INTEGER NOT NULL CHECK(attempt BETWEEN 1 AND 16),
    worker TEXT,
    first_generation INTEGER NOT NULL REFERENCES scheduler_lab_generation(generation),
    baseline INTEGER NOT NULL CHECK(baseline IN (0,1)),
    PRIMARY KEY(job_id,due_ms,attempt),
    FOREIGN KEY(job_id,due_ms) REFERENCES scheduler_lab_occurrence(job_id,due_ms),
    CHECK(baseline=1 OR worker IS NOT NULL)
) STRICT, WITHOUT ROWID;
CREATE TABLE scheduler_lab_job_event (
    job_id TEXT NOT NULL REFERENCES scheduler_lab_job(job_id),
    generation INTEGER NOT NULL REFERENCES scheduler_lab_generation(generation),
    paused INTEGER NOT NULL CHECK(paused IN (0,1)),
    PRIMARY KEY(job_id,generation)
) STRICT, WITHOUT ROWID;
CREATE TABLE scheduler_lab_occurrence_event (
    job_id TEXT NOT NULL,
    due_ms INTEGER NOT NULL,
    generation INTEGER NOT NULL REFERENCES scheduler_lab_generation(generation),
    state TEXT NOT NULL CHECK(state IN ('Pending','Claimed','Running','CancelRequested','Unknown','Succeeded','Failed','Skipped','Cancelled','Expired')),
    attempt INTEGER NOT NULL CHECK(attempt BETWEEN 0 AND 16),
    record TEXT NOT NULL CHECK(json_valid(record)),
    PRIMARY KEY(job_id,due_ms,generation),
    FOREIGN KEY(job_id,due_ms) REFERENCES scheduler_lab_occurrence(job_id,due_ms)
) STRICT, WITHOUT ROWID;

-- Defensive uniqueness in addition to the validated Rust checkpoint.
CREATE UNIQUE INDEX scheduler_lab_active_job ON scheduler_lab_occurrence(job_id)
WHERE state IN ('Claimed','Running','CancelRequested','Unknown');
CREATE UNIQUE INDEX scheduler_lab_active_worker ON scheduler_lab_occurrence(json_extract(record,'$.lease.worker'))
WHERE state IN ('Claimed','Running','CancelRequested','Unknown');

-- JSON is the versioned serde wire format, cast BLOB to TEXT explicitly.
CREATE VIEW scheduler_lab_expected_job AS
SELECT json_extract(j.value,'$.job.id') AS job_id,
       json_extract(j.value,'$.job.revision') AS revision,
       json_extract(j.value,'$.job') AS configuration,
       json_extract(j.value,'$.paused') AS paused
FROM scheduler_lab_checkpoint c, json_each(CAST(c.payload AS TEXT),'$.jobs') j;
CREATE VIEW scheduler_lab_expected_occurrence AS
SELECT json_extract(j.value,'$.job.id') AS job_id,
       json_extract(r.value,'$.occurrence.due_ms') AS due_ms,
       json_extract(r.value,'$.occurrence.latest_start_ms') AS latest_start_ms,
       json_extract(r.value,'$.state') AS state,
       json_extract(r.value,'$.attempt') AS attempt,
       json_extract(r.value,'$.lease.worker') AS worker,
       r.value AS record
FROM scheduler_lab_checkpoint c, json_each(CAST(c.payload AS TEXT),'$.jobs') j,
     json_each(j.value,'$.records') r;

CREATE TRIGGER scheduler_lab_generation_no_update BEFORE UPDATE ON scheduler_lab_generation
BEGIN SELECT RAISE(ABORT,'generation retained'); END;
CREATE TRIGGER scheduler_lab_generation_no_delete BEFORE DELETE ON scheduler_lab_generation
BEGIN SELECT RAISE(ABORT,'generation retained'); END;
CREATE TRIGGER scheduler_lab_revision_no_update BEFORE UPDATE ON scheduler_lab_revision
BEGIN SELECT RAISE(ABORT,'revision retained'); END;
CREATE TRIGGER scheduler_lab_revision_no_delete BEFORE DELETE ON scheduler_lab_revision
BEGIN SELECT RAISE(ABORT,'revision retained'); END;
CREATE TRIGGER scheduler_lab_job_no_delete BEFORE DELETE ON scheduler_lab_job
BEGIN SELECT RAISE(ABORT,'job identity retained'); END;
CREATE TRIGGER scheduler_lab_job_identity BEFORE UPDATE ON scheduler_lab_job
WHEN NEW.job_id<>OLD.job_id OR NEW.revision<>OLD.revision OR NEW.first_generation<>OLD.first_generation
BEGIN SELECT RAISE(ABORT,'job identity retained'); END;
CREATE TRIGGER scheduler_lab_occurrence_no_delete BEFORE DELETE ON scheduler_lab_occurrence
BEGIN SELECT RAISE(ABORT,'occurrence retained'); END;
CREATE TRIGGER scheduler_lab_occurrence_transition BEFORE UPDATE ON scheduler_lab_occurrence
WHEN NEW.job_id<>OLD.job_id OR NEW.due_ms<>OLD.due_ms OR NEW.latest_start_ms<>OLD.latest_start_ms
 OR (OLD.state IN ('Succeeded','Failed','Skipped','Cancelled','Expired') AND NEW.record<>OLD.record)
 OR NEW.attempt<OLD.attempt OR NEW.attempt>OLD.attempt+1
 OR (NEW.attempt<>OLD.attempt AND NOT(OLD.state='Pending' AND NEW.state='Claimed'))
 OR (OLD.state<>NEW.state AND NOT(
     (OLD.state='Pending' AND NEW.state IN ('Claimed','Skipped','Cancelled','Expired')) OR
     (OLD.state='Claimed' AND NEW.state IN ('Pending','Running','Failed','Unknown','CancelRequested')) OR
     (OLD.state='Running' AND NEW.state IN ('Succeeded','Failed','Cancelled','CancelRequested','Unknown')) OR
     (OLD.state='CancelRequested' AND NEW.state IN ('Unknown','Succeeded','Failed','Cancelled')) OR
     (OLD.state='Unknown' AND NEW.state IN ('Succeeded','Failed','Cancelled'))
 ))
BEGIN SELECT RAISE(ABORT,'invalid occurrence transition'); END;
CREATE TRIGGER scheduler_lab_attempt_no_update BEFORE UPDATE ON scheduler_lab_attempt
BEGIN SELECT RAISE(ABORT,'attempt retained'); END;
CREATE TRIGGER scheduler_lab_attempt_no_delete BEFORE DELETE ON scheduler_lab_attempt
BEGIN SELECT RAISE(ABORT,'attempt retained'); END;
CREATE TRIGGER scheduler_lab_job_event_no_update BEFORE UPDATE ON scheduler_lab_job_event
BEGIN SELECT RAISE(ABORT,'job event retained'); END;
CREATE TRIGGER scheduler_lab_job_event_no_delete BEFORE DELETE ON scheduler_lab_job_event
BEGIN SELECT RAISE(ABORT,'job event retained'); END;
CREATE TRIGGER scheduler_lab_occurrence_event_no_update BEFORE UPDATE ON scheduler_lab_occurrence_event
BEGIN SELECT RAISE(ABORT,'occurrence event retained'); END;
CREATE TRIGGER scheduler_lab_occurrence_event_no_delete BEFORE DELETE ON scheduler_lab_occurrence_event
BEGIN SELECT RAISE(ABORT,'occurrence event retained'); END;
PRAGMA user_version=2;
