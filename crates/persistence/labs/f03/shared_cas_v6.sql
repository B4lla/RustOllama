-- Additive lab migration. A batch is an append-only membership receipt.
-- Its JSON hash and event boundary are checked by the Rust replay.
CREATE TABLE cas_catalog_admission(
    scope TEXT NOT NULL REFERENCES cas_catalog(scope),
    sequence INTEGER NOT NULL CHECK(sequence BETWEEN 1 AND 4096),
    event_generation INTEGER NOT NULL CHECK(event_generation BETWEEN 0 AND 4096),
    previous_sha256 TEXT CHECK(length(previous_sha256)=64 AND previous_sha256 NOT GLOB '*[^0-9a-f]*'),
    sha256 TEXT NOT NULL CHECK(length(sha256)=64 AND sha256 NOT GLOB '*[^0-9a-f]*'),
    recorded_ms INTEGER NOT NULL CHECK(recorded_ms>=0),
    batch_json TEXT NOT NULL CHECK(length(CAST(batch_json AS BLOB)) BETWEEN 1 AND 131072 AND json_valid(batch_json)),
    PRIMARY KEY(scope,sequence)
) STRICT, WITHOUT ROWID;
CREATE TRIGGER cas_catalog_admission_insert BEFORE INSERT ON cas_catalog_admission
WHEN EXISTS(SELECT 1 FROM cas_catalog_admission WHERE scope=NEW.scope AND sequence=NEW.sequence)
 OR NOT EXISTS(SELECT 1 FROM cas_catalog c WHERE c.scope=NEW.scope
   AND NEW.sequence=1+coalesce((SELECT max(a.sequence) FROM cas_catalog_admission a WHERE a.scope=c.scope),0)
   AND NEW.previous_sha256 IS (SELECT a.sha256 FROM cas_catalog_admission a WHERE a.scope=c.scope ORDER BY a.sequence DESC LIMIT 1)
   AND NEW.event_generation=coalesce((SELECT max(e.generation) FROM cas_catalog_event e WHERE e.scope=c.scope),c.base_generation)
   AND NEW.recorded_ms>=coalesce((SELECT e.recorded_ms FROM cas_catalog_event e WHERE e.scope=c.scope ORDER BY e.generation DESC LIMIT 1),c.activated_ms)
   AND NEW.recorded_ms>=coalesce((SELECT a.recorded_ms FROM cas_catalog_admission a WHERE a.scope=c.scope ORDER BY a.sequence DESC LIMIT 1),c.activated_ms))
BEGIN SELECT RAISE(ABORT,'invalid admission boundary'); END;
CREATE TRIGGER cas_catalog_admission_no_update BEFORE UPDATE ON cas_catalog_admission
BEGIN SELECT RAISE(ABORT,'immutable admission'); END;
CREATE TRIGGER cas_catalog_admission_no_delete BEFORE DELETE ON cas_catalog_admission
BEGIN SELECT RAISE(ABORT,'admission retained'); END;
CREATE TRIGGER cas_catalog_event_after_admission BEFORE INSERT ON cas_catalog_event
WHEN NEW.recorded_ms<coalesce((SELECT a.recorded_ms FROM cas_catalog_admission a WHERE a.scope=NEW.scope ORDER BY a.sequence DESC LIMIT 1),0)
BEGIN SELECT RAISE(ABORT,'event before admission'); END;
PRAGMA user_version=6;
