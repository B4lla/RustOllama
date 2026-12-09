-- Independent reconciliation audit and logical routing journal. No runtime binding.
CREATE TABLE cas_catalog_reconcile(
    scope TEXT NOT NULL REFERENCES cas_catalog(scope),
    plan_sha256 TEXT NOT NULL CHECK(length(plan_sha256)=64 AND plan_sha256 NOT GLOB '*[^0-9a-f]*'),
    first_generation INTEGER NOT NULL CHECK(first_generation BETWEEN 1 AND 4096),
    last_generation INTEGER NOT NULL CHECK(last_generation BETWEEN first_generation AND 4096),
    record_sha256 TEXT NOT NULL CHECK(length(record_sha256)=64 AND record_sha256 NOT GLOB '*[^0-9a-f]*'),
    record_json TEXT NOT NULL CHECK(length(CAST(record_json AS BLOB)) BETWEEN 1 AND 8388608 AND json_valid(record_json)),
    PRIMARY KEY(scope,plan_sha256)
) STRICT, WITHOUT ROWID;
CREATE TRIGGER cas_catalog_reconcile_insert BEFORE INSERT ON cas_catalog_reconcile
WHEN EXISTS(SELECT 1 FROM cas_catalog_reconcile WHERE scope=NEW.scope AND (plan_sha256=NEW.plan_sha256 OR
    NOT (last_generation<NEW.first_generation OR first_generation>NEW.last_generation)))
 OR (SELECT count(*) FROM cas_catalog_event WHERE scope=NEW.scope AND generation BETWEEN NEW.first_generation AND NEW.last_generation)
    <> NEW.last_generation-NEW.first_generation+1
 OR NEW.last_generation<>(SELECT max(generation) FROM cas_catalog_event WHERE scope=NEW.scope)
BEGIN SELECT RAISE(ABORT,'invalid reconciliation range'); END;
CREATE TRIGGER cas_catalog_reconcile_no_update BEFORE UPDATE ON cas_catalog_reconcile
BEGIN SELECT RAISE(ABORT,'reconciliation immutable'); END;
CREATE TRIGGER cas_catalog_reconcile_no_delete BEFORE DELETE ON cas_catalog_reconcile
BEGIN SELECT RAISE(ABORT,'reconciliation retained'); END;
CREATE TABLE cas_library_selection(
    scope TEXT NOT NULL CHECK(length(scope) BETWEEN 1 AND 1024 AND json_valid(scope)),
    sequence INTEGER NOT NULL CHECK(sequence BETWEEN 1 AND 4096),
    previous_sha256 TEXT CHECK(length(previous_sha256)=64 AND previous_sha256 NOT GLOB '*[^0-9a-f]*'),
    sha256 TEXT NOT NULL CHECK(length(sha256)=64 AND sha256 NOT GLOB '*[^0-9a-f]*'),
    recorded_ms INTEGER NOT NULL CHECK(recorded_ms>=0),
    record_json TEXT NOT NULL CHECK(length(CAST(record_json AS BLOB)) BETWEEN 1 AND 16384 AND json_valid(record_json)),
    PRIMARY KEY(scope,sequence)
) STRICT, WITHOUT ROWID;
CREATE TRIGGER cas_library_selection_insert BEFORE INSERT ON cas_library_selection
WHEN EXISTS(SELECT 1 FROM cas_library_selection WHERE scope=NEW.scope AND sequence=NEW.sequence)
 OR NEW.sequence<>1+coalesce((SELECT max(sequence) FROM cas_library_selection WHERE scope=NEW.scope),0)
 OR NEW.previous_sha256 IS NOT (SELECT sha256 FROM cas_library_selection WHERE scope=NEW.scope ORDER BY sequence DESC LIMIT 1)
 OR NEW.recorded_ms<coalesce((SELECT recorded_ms FROM cas_library_selection WHERE scope=NEW.scope ORDER BY sequence DESC LIMIT 1),0)
BEGIN SELECT RAISE(ABORT,'invalid selection chain'); END;
CREATE TRIGGER cas_library_selection_no_update BEFORE UPDATE ON cas_library_selection
BEGIN SELECT RAISE(ABORT,'selection immutable'); END;
CREATE TRIGGER cas_library_selection_no_delete BEFORE DELETE ON cas_library_selection
BEGIN SELECT RAISE(ABORT,'selection retained'); END;
PRAGMA user_version=7;
