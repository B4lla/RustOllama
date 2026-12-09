-- Scope-local semantic catalog activation, immutable membership and append-only
-- events. All copied identities remain protected until a future retention policy.
CREATE TABLE cas_catalog(
    scope TEXT PRIMARY KEY NOT NULL CHECK(length(scope) BETWEEN 1 AND 1024 AND json_valid(scope)),
    plan_sha256 TEXT NOT NULL CHECK(length(plan_sha256)=64 AND plan_sha256 NOT GLOB '*[^0-9a-f]*'),
    activation_sha256 TEXT NOT NULL CHECK(length(activation_sha256)=64 AND activation_sha256 NOT GLOB '*[^0-9a-f]*'),
    seed_json TEXT NOT NULL CHECK(length(CAST(seed_json AS BLOB)) BETWEEN 1 AND 8388608 AND json_valid(seed_json)),
    base_generation INTEGER NOT NULL CHECK(base_generation BETWEEN 0 AND 4096),
    base_sha256 TEXT CHECK(length(base_sha256)=64 AND base_sha256 NOT GLOB '*[^0-9a-f]*'),
    activated_ms INTEGER NOT NULL CHECK(activated_ms>=0),
    CHECK(base_generation=0 OR base_sha256 IS NOT NULL)
) STRICT, WITHOUT ROWID;
CREATE TABLE cas_catalog_member(
    scope TEXT NOT NULL REFERENCES cas_catalog(scope),
    namespace TEXT NOT NULL CHECK(namespace IN ('model','artifact')),
    ref_id TEXT NOT NULL,
    sha256 TEXT NOT NULL CHECK(length(sha256)=64 AND sha256 NOT GLOB '*[^0-9a-f]*'),
    PRIMARY KEY(scope,namespace,ref_id),
    FOREIGN KEY(scope,namespace,ref_id) REFERENCES cas_ref(scope,namespace,id)
) STRICT, WITHOUT ROWID;
CREATE TABLE cas_catalog_event(
    scope TEXT NOT NULL REFERENCES cas_catalog(scope),
    generation INTEGER NOT NULL CHECK(generation BETWEEN 1 AND 4096),
    previous_sha256 TEXT CHECK(length(previous_sha256)=64 AND previous_sha256 NOT GLOB '*[^0-9a-f]*'),
    sha256 TEXT NOT NULL CHECK(length(sha256)=64 AND sha256 NOT GLOB '*[^0-9a-f]*'),
    recorded_ms INTEGER NOT NULL CHECK(recorded_ms>=0),
    event_json TEXT NOT NULL CHECK(length(CAST(event_json AS BLOB)) BETWEEN 1 AND 4096 AND json_valid(event_json)),
    PRIMARY KEY(scope,generation)
) STRICT, WITHOUT ROWID;
CREATE TRIGGER cas_catalog_insert BEFORE INSERT ON cas_catalog
WHEN EXISTS(SELECT 1 FROM cas_catalog WHERE scope=NEW.scope)
BEGIN SELECT RAISE(ABORT,'catalog already activated'); END;
CREATE TRIGGER cas_catalog_no_update BEFORE UPDATE ON cas_catalog
BEGIN SELECT RAISE(ABORT,'immutable catalog seed'); END;
CREATE TRIGGER cas_catalog_no_delete BEFORE DELETE ON cas_catalog
BEGIN SELECT RAISE(ABORT,'catalog retained'); END;
CREATE TRIGGER cas_catalog_member_insert BEFORE INSERT ON cas_catalog_member
WHEN EXISTS(SELECT 1 FROM cas_catalog_member WHERE scope=NEW.scope AND namespace=NEW.namespace AND ref_id=NEW.ref_id)
 OR NOT EXISTS(SELECT 1 FROM cas_ref WHERE scope=NEW.scope AND namespace=NEW.namespace AND id=NEW.ref_id
              AND sha256=NEW.sha256 AND retired_ms IS NULL)
 OR EXISTS(SELECT 1 FROM cas_recovery WHERE sha256=NEW.sha256
           AND (phase IN ('prepared','quarantined','purge_intent') OR (kind='retired' AND phase='completed')))
BEGIN SELECT RAISE(ABORT,'invalid catalog member'); END;
CREATE TRIGGER cas_catalog_member_no_update BEFORE UPDATE ON cas_catalog_member
BEGIN SELECT RAISE(ABORT,'immutable membership'); END;
CREATE TRIGGER cas_catalog_member_no_delete BEFORE DELETE ON cas_catalog_member
BEGIN SELECT RAISE(ABORT,'catalog membership retained'); END;
CREATE TRIGGER cas_catalog_protect_ref BEFORE UPDATE ON cas_ref
WHEN NEW.retired_ms IS NOT NULL AND EXISTS(SELECT 1 FROM cas_catalog_member
     WHERE scope=OLD.scope AND namespace=OLD.namespace AND ref_id=OLD.id)
BEGIN SELECT RAISE(ABORT,'catalog protects reference'); END;
CREATE TRIGGER cas_catalog_event_insert BEFORE INSERT ON cas_catalog_event
WHEN EXISTS(SELECT 1 FROM cas_catalog_event WHERE scope=NEW.scope AND generation=NEW.generation)
 OR NOT EXISTS(SELECT 1 FROM cas_catalog c WHERE c.scope=NEW.scope
   AND NEW.generation=1+coalesce((SELECT max(e.generation) FROM cas_catalog_event e WHERE e.scope=c.scope),c.base_generation)
   AND NEW.previous_sha256 IS CASE WHEN EXISTS(SELECT 1 FROM cas_catalog_event e WHERE e.scope=c.scope)
       THEN (SELECT e.sha256 FROM cas_catalog_event e WHERE e.scope=c.scope ORDER BY e.generation DESC LIMIT 1)
       ELSE c.base_sha256 END
   AND NEW.recorded_ms>=coalesce((SELECT e.recorded_ms FROM cas_catalog_event e WHERE e.scope=c.scope ORDER BY e.generation DESC LIMIT 1),c.activated_ms))
BEGIN SELECT RAISE(ABORT,'catalog head mismatch'); END;
CREATE TRIGGER cas_catalog_event_no_update BEFORE UPDATE ON cas_catalog_event
BEGIN SELECT RAISE(ABORT,'immutable catalog event'); END;
CREATE TRIGGER cas_catalog_event_no_delete BEFORE DELETE ON cas_catalog_event
BEGIN SELECT RAISE(ABORT,'catalog events retained'); END;
PRAGMA user_version=5;
