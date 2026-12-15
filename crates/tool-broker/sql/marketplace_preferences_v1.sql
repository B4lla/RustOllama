-- Candidate only; coordinate F01 migration before production deployment.
CREATE TABLE marketplace_preferences_v1 (
    owner TEXT NOT NULL CHECK(length(owner) BETWEEN 1 AND 128),
    workspace TEXT NOT NULL CHECK(length(workspace) BETWEEN 1 AND 128),
    revision INTEGER NOT NULL CHECK(typeof(revision)='integer' AND revision>=0),
    manifests TEXT NOT NULL CHECK(length(CAST(manifests AS BLOB)) BETWEEN 2 AND 262144),
    PRIMARY KEY(owner,workspace),
    CHECK(revision>0 OR manifests='[]')
) STRICT;
CREATE TRIGGER marketplace_preferences_v1_no_replace
BEFORE INSERT ON marketplace_preferences_v1
WHEN EXISTS(SELECT 1 FROM marketplace_preferences_v1 WHERE owner=NEW.owner AND workspace=NEW.workspace)
BEGIN SELECT RAISE(ABORT,'marketplace duplicate'); END;
CREATE TRIGGER marketplace_preferences_v1_revision
BEFORE UPDATE ON marketplace_preferences_v1
WHEN NEW.owner<>OLD.owner OR NEW.workspace<>OLD.workspace OR NEW.revision<>OLD.revision+1
BEGIN SELECT RAISE(ABORT,'marketplace revision'); END;
CREATE TRIGGER marketplace_preferences_v1_no_delete
BEFORE DELETE ON marketplace_preferences_v1
BEGIN SELECT RAISE(ABORT,'marketplace delete'); END;
