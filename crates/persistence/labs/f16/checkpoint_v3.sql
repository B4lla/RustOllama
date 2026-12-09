-- Isolated SQLite lab v2 -> v3. Checkpoint wire remains v1-v4.
-- Execute inside adapter transaction. Generated fields are indexed/typed projections.
CREATE TABLE scheduler_lab_calendar (
    job_id TEXT NOT NULL,
    record TEXT NOT NULL CHECK(json_valid(record) AND json_type(record)='object'),
    zone TEXT GENERATED ALWAYS AS (json_extract(record,'$.zone')) VIRTUAL NOT NULL,
    rrule TEXT GENERATED ALWAYS AS (json_extract(record,'$.rule')) VIRTUAL,
    tzdb TEXT GENERATED ALWAYS AS (json_extract(record,'$.tzdb_version')) VIRTUAL NOT NULL,
    covered_until INTEGER GENERATED ALWAYS AS (json_extract(record,'$.through_ms')) VIRTUAL NOT NULL CHECK(typeof(json_extract(record,'$.through_ms'))='integer' AND covered_until>=0),
    PRIMARY KEY(job_id),
    FOREIGN KEY(job_id) REFERENCES scheduler_lab_job(job_id)
) STRICT, WITHOUT ROWID;

CREATE TABLE scheduler_lab_lineage (
    job_id TEXT NOT NULL,
    record TEXT NOT NULL CHECK(json_valid(record) AND json_type(record)='object'),
    predecessor TEXT GENERATED ALWAYS AS (json_extract(record,'$.predecessor')) VIRTUAL NOT NULL,
    link_kind TEXT GENERATED ALWAYS AS (json_extract(record,'$.kind')) VIRTUAL NOT NULL,
    PRIMARY KEY(job_id),
    FOREIGN KEY(job_id) REFERENCES scheduler_lab_job(job_id),
    FOREIGN KEY(predecessor) REFERENCES scheduler_lab_job(job_id),
    UNIQUE(predecessor),
    CHECK(predecessor<>job_id)
) STRICT, WITHOUT ROWID;

CREATE TABLE scheduler_lab_control (
    job_id TEXT NOT NULL,
    record TEXT NOT NULL CHECK(json_valid(record) AND json_type(record)='object'),
    token_limit INTEGER GENERATED ALWAYS AS (json_extract(record,'$.budget.total_tokens')) VIRTUAL NOT NULL CHECK(typeof(json_extract(record,'$.budget.total_tokens'))='integer' AND token_limit>0),
    runtime_limit INTEGER GENERATED ALWAYS AS (json_extract(record,'$.budget.total_runtime_ms')) VIRTUAL NOT NULL CHECK(typeof(json_extract(record,'$.budget.total_runtime_ms'))='integer' AND runtime_limit>0),
    epoch INTEGER GENERATED ALWAYS AS (json_extract(record,'$.epoch')) VIRTUAL NOT NULL CHECK(typeof(json_extract(record,'$.epoch'))='integer' AND epoch>=0),
    charged_tokens INTEGER GENERATED ALWAYS AS (json_extract(record,'$.charged_tokens')) VIRTUAL NOT NULL CHECK(typeof(json_extract(record,'$.charged_tokens'))='integer' AND charged_tokens>=0),
    charged_runtime INTEGER GENERATED ALWAYS AS (json_extract(record,'$.charged_runtime_ms')) VIRTUAL NOT NULL CHECK(typeof(json_extract(record,'$.charged_runtime_ms'))='integer' AND charged_runtime>=0),
    PRIMARY KEY(job_id),
    FOREIGN KEY(job_id) REFERENCES scheduler_lab_job(job_id)
) STRICT, WITHOUT ROWID;

CREATE TABLE scheduler_lab_grant (
    job_id TEXT NOT NULL,
    entity_id TEXT NOT NULL,
    record TEXT NOT NULL CHECK(json_valid(record) AND json_type(record)='object'),
    due_ms INTEGER GENERATED ALWAYS AS (json_extract(record,'$.reference.due_ms')) VIRTUAL NOT NULL CHECK(typeof(json_extract(record,'$.reference.due_ms'))='integer' AND due_ms>=0),
    revoked INTEGER GENERATED ALWAYS AS (json_extract(record,'$.revoked')) VIRTUAL NOT NULL CHECK(typeof(json_extract(record,'$.revoked'))='integer' AND revoked>=0),
    valid_until INTEGER GENERATED ALWAYS AS (json_extract(record,'$.reference.valid_until_ms')) VIRTUAL NOT NULL CHECK(typeof(json_extract(record,'$.reference.valid_until_ms'))='integer' AND valid_until>=0),
    PRIMARY KEY(job_id,entity_id),
    FOREIGN KEY(job_id) REFERENCES scheduler_lab_job(job_id),
    FOREIGN KEY(job_id,due_ms) REFERENCES scheduler_lab_occurrence(job_id,due_ms),
    CHECK(revoked IN (0,1)),
    CHECK(entity_id=json_extract(record,'$.reference.id'))
) STRICT, WITHOUT ROWID;

CREATE TABLE scheduler_lab_shared (
    entity_id TEXT NOT NULL,
    record TEXT NOT NULL CHECK(json_valid(record) AND json_type(record)='object'),
    draining INTEGER GENERATED ALWAYS AS (json_extract(record,'$.draining')) VIRTUAL NOT NULL CHECK(typeof(json_extract(record,'$.draining'))='integer' AND draining>=0),
    token_limit INTEGER GENERATED ALWAYS AS (json_extract(record,'$.budget.total_tokens')) VIRTUAL NOT NULL CHECK(typeof(json_extract(record,'$.budget.total_tokens'))='integer' AND token_limit>=0),
    runtime_limit INTEGER GENERATED ALWAYS AS (json_extract(record,'$.budget.total_runtime_ms')) VIRTUAL NOT NULL CHECK(typeof(json_extract(record,'$.budget.total_runtime_ms'))='integer' AND runtime_limit>=0),
    PRIMARY KEY(entity_id),
    CHECK(entity_id='scope'),
    CHECK(draining IN (0,1))
) STRICT, WITHOUT ROWID;

CREATE TABLE scheduler_lab_meta_boundary (
    singleton INTEGER PRIMARY KEY CHECK(singleton=1),
    baseline_generation INTEGER REFERENCES scheduler_lab_generation(generation)
) STRICT;
CREATE TABLE scheduler_lab_meta_event (
    kind TEXT NOT NULL CHECK(kind IN ('calendar','lineage','control','grant','shared')),
    job_id TEXT NOT NULL, entity_id TEXT NOT NULL,
    generation INTEGER NOT NULL REFERENCES scheduler_lab_generation(generation),
    baseline INTEGER NOT NULL CHECK(baseline IN (0,1)),
    record TEXT NOT NULL CHECK(json_valid(record) AND json_type(record)='object'),
    PRIMARY KEY(kind,job_id,entity_id,generation)
) STRICT, WITHOUT ROWID;
CREATE TABLE scheduler_lab_operation_detail (
    generation INTEGER PRIMARY KEY REFERENCES scheduler_lab_generation(generation),
    detail TEXT NOT NULL CHECK(detail IN ('initialize','restore','register','advance','pause','claim','start','renew','reject_before_dispatch','cancel','reconcile','unspecified','replace_pending','register_calendar','replace_calendar','extend_horizon','recover_missed','enable_coordinator','drain','resume_coordinator','worker_lost','claim_selected','enable_control','add_grant_ref','revoke_grant_ref','controlled_claim','observe_control','controlled_start','controlled_heartbeat','controlled_reject','controlled_reconcile'))
) STRICT;

CREATE VIEW scheduler_lab_expected_meta AS
WITH jobs AS (
    SELECT json_extract(j.value,'$.job.id') AS job_id,j.value AS entry
    FROM scheduler_lab_checkpoint c,json_each(CAST(c.payload AS TEXT),'$.jobs') j
)
SELECT 'calendar' AS kind,job_id,'' AS entity_id,json_extract(entry,'$.plan') AS record
FROM jobs WHERE json_type(entry,'$.plan')='object'
UNION ALL SELECT 'lineage',job_id,'',json_extract(entry,'$.lineage')
FROM jobs WHERE json_type(entry,'$.lineage')='object'
UNION ALL SELECT 'control',job_id,'',json_remove(json_extract(entry,'$.control'),'$.grants')
FROM jobs WHERE json_type(entry,'$.control')='object'
UNION ALL SELECT 'grant',job_id,g.key,g.value
FROM jobs,json_each(entry,'$.control.grants') g
UNION ALL SELECT 'shared','','scope',json_extract(CAST(payload AS TEXT),'$.shared')
FROM scheduler_lab_checkpoint WHERE json_type(CAST(payload AS TEXT),'$.shared')='object';
CREATE VIEW scheduler_lab_actual_meta AS
SELECT 'calendar' AS kind,job_id,'' AS entity_id,record FROM scheduler_lab_calendar
UNION ALL SELECT 'lineage' AS kind,job_id,'' AS entity_id,record FROM scheduler_lab_lineage
UNION ALL SELECT 'control' AS kind,job_id,'' AS entity_id,record FROM scheduler_lab_control
UNION ALL SELECT 'grant' AS kind,job_id,entity_id,record FROM scheduler_lab_grant
UNION ALL SELECT 'shared' AS kind,'' AS job_id,entity_id,record FROM scheduler_lab_shared;

CREATE TRIGGER scheduler_lab_calendar_no_delete BEFORE DELETE ON scheduler_lab_calendar
BEGIN SELECT RAISE(ABORT,'metadata retained'); END;
CREATE TRIGGER scheduler_lab_calendar_identity BEFORE UPDATE ON scheduler_lab_calendar
WHEN NEW.job_id<>OLD.job_id OR NEW.covered_until<OLD.covered_until OR json_remove(NEW.record,'$.through_ms')<>json_remove(OLD.record,'$.through_ms')
BEGIN SELECT RAISE(ABORT,'invalid metadata evolution'); END;
CREATE TRIGGER scheduler_lab_lineage_no_delete BEFORE DELETE ON scheduler_lab_lineage
BEGIN SELECT RAISE(ABORT,'metadata retained'); END;
CREATE TRIGGER scheduler_lab_lineage_identity BEFORE UPDATE ON scheduler_lab_lineage
WHEN NEW.job_id<>OLD.job_id OR NEW.record<>OLD.record
BEGIN SELECT RAISE(ABORT,'invalid metadata evolution'); END;
CREATE TRIGGER scheduler_lab_control_no_delete BEFORE DELETE ON scheduler_lab_control
BEGIN SELECT RAISE(ABORT,'metadata retained'); END;
CREATE TRIGGER scheduler_lab_control_identity BEFORE UPDATE ON scheduler_lab_control
WHEN NEW.job_id<>OLD.job_id OR NEW.epoch<OLD.epoch OR NEW.charged_tokens<OLD.charged_tokens OR NEW.charged_runtime<OLD.charged_runtime OR json_extract(NEW.record,'$.budget')<>json_extract(OLD.record,'$.budget')
BEGIN SELECT RAISE(ABORT,'invalid metadata evolution'); END;
CREATE TRIGGER scheduler_lab_grant_no_delete BEFORE DELETE ON scheduler_lab_grant
BEGIN SELECT RAISE(ABORT,'metadata retained'); END;
CREATE TRIGGER scheduler_lab_grant_identity BEFORE UPDATE ON scheduler_lab_grant
WHEN NEW.job_id<>OLD.job_id OR NEW.entity_id<>OLD.entity_id OR NEW.revoked<OLD.revoked OR json_extract(NEW.record,'$.reference')<>json_extract(OLD.record,'$.reference')
BEGIN SELECT RAISE(ABORT,'invalid metadata evolution'); END;
CREATE TRIGGER scheduler_lab_shared_no_delete BEFORE DELETE ON scheduler_lab_shared
BEGIN SELECT RAISE(ABORT,'metadata retained'); END;
CREATE TRIGGER scheduler_lab_shared_identity BEFORE UPDATE ON scheduler_lab_shared
WHEN NEW.entity_id<>OLD.entity_id OR json_extract(NEW.record,'$.budget')<>json_extract(OLD.record,'$.budget')
BEGIN SELECT RAISE(ABORT,'invalid metadata evolution'); END;
CREATE TRIGGER scheduler_lab_meta_boundary_no_update BEFORE UPDATE ON scheduler_lab_meta_boundary
BEGIN SELECT RAISE(ABORT,'metadata history retained'); END;
CREATE TRIGGER scheduler_lab_meta_boundary_no_delete BEFORE DELETE ON scheduler_lab_meta_boundary
BEGIN SELECT RAISE(ABORT,'metadata history retained'); END;
CREATE TRIGGER scheduler_lab_meta_event_no_update BEFORE UPDATE ON scheduler_lab_meta_event
BEGIN SELECT RAISE(ABORT,'metadata history retained'); END;
CREATE TRIGGER scheduler_lab_meta_event_no_delete BEFORE DELETE ON scheduler_lab_meta_event
BEGIN SELECT RAISE(ABORT,'metadata history retained'); END;
CREATE TRIGGER scheduler_lab_operation_detail_no_update BEFORE UPDATE ON scheduler_lab_operation_detail
BEGIN SELECT RAISE(ABORT,'metadata history retained'); END;
CREATE TRIGGER scheduler_lab_operation_detail_no_delete BEFORE DELETE ON scheduler_lab_operation_detail
BEGIN SELECT RAISE(ABORT,'metadata history retained'); END;
PRAGMA user_version=3;
