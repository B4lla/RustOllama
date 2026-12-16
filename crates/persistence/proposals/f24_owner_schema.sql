-- Candidate F24 migration. Apply only through the central migration registry,
-- after owner_workspace/owner_project/local_owner; no user_version change here.
CREATE TABLE f24_scope_bindings (
  scope BLOB PRIMARY KEY NOT NULL CHECK(length(scope)=32 AND scope<>zeroblob(32)),
  owner_id TEXT NOT NULL,
  workspace_id TEXT NOT NULL,
  project_id TEXT NOT NULL,
  UNIQUE(owner_id,project_id),
  FOREIGN KEY(owner_id,workspace_id) REFERENCES owner_workspace(owner_id,workspace_id),
  FOREIGN KEY(owner_id,project_id) REFERENCES owner_project(owner_id,project_id)
) STRICT;
CREATE TRIGGER f24_scope_bind_live BEFORE INSERT ON f24_scope_bindings
WHEN NOT EXISTS (
  SELECT 1 FROM owner_project p JOIN owner_workspace w USING(owner_id,workspace_id)
  JOIN local_owner l USING(owner_id)
  WHERE p.owner_id=NEW.owner_id AND p.workspace_id=NEW.workspace_id
    AND p.project_id=NEW.project_id AND p.retired=0 AND w.retired=0
    AND l.singleton=1
) OR (SELECT count(*) FROM f24_scope_bindings)>=512
BEGIN SELECT RAISE(ABORT,'F24 scope unavailable'); END;
CREATE TRIGGER f24_scope_no_update BEFORE UPDATE ON f24_scope_bindings
BEGIN SELECT RAISE(ABORT,'F24 scope identity immutable'); END;
CREATE TRIGGER f24_scope_no_delete BEFORE DELETE ON f24_scope_bindings
BEGIN SELECT RAISE(ABORT,'F24 scope identity retained'); END;
CREATE TABLE f24_journal_heads (
  scope BLOB PRIMARY KEY NOT NULL REFERENCES f24_scope_bindings(scope) CHECK(length(scope)=32),
  revision INTEGER NOT NULL CHECK(revision BETWEEN 0 AND 4096)
) STRICT;
CREATE TABLE f24_journal_events (
  scope BLOB NOT NULL REFERENCES f24_journal_heads(scope),
  revision INTEGER NOT NULL CHECK(revision BETWEEN 1 AND 4096),
  payload BLOB NOT NULL CHECK(length(payload) BETWEEN 1 AND 32768),
  digest BLOB NOT NULL CHECK(length(digest)=32),
  PRIMARY KEY(scope,revision)
) STRICT;
CREATE TABLE f24_settings (
  scope BLOB PRIMARY KEY NOT NULL REFERENCES f24_scope_bindings(scope) CHECK(length(scope)=32),
  revision INTEGER NOT NULL CHECK(revision>0),
  payload BLOB NOT NULL CHECK(length(payload) BETWEEN 1 AND 2097152),
  digest BLOB NOT NULL CHECK(length(digest)=32)
) STRICT;
CREATE TABLE f24_trial_steps (
  scope BLOB NOT NULL REFERENCES f24_scope_bindings(scope) CHECK(length(scope)=32),
  campaign BLOB NOT NULL CHECK(length(campaign)=32),
  sequence INTEGER NOT NULL CHECK(sequence BETWEEN 1 AND 259),
  state INTEGER NOT NULL CHECK(state BETWEEN 0 AND 4),
  payload BLOB NOT NULL CHECK(length(payload) BETWEEN 1 AND 32768),
  digest BLOB NOT NULL CHECK(length(digest)=32),
  PRIMARY KEY(scope,campaign,sequence)
) STRICT;
CREATE INDEX f24_trial_unresolved ON f24_trial_steps(scope,state);
CREATE UNIQUE INDEX f24_trial_one_unresolved ON f24_trial_steps(scope) WHERE state IN (0,1,4);
CREATE TRIGGER f24_trial_live BEFORE INSERT ON f24_trial_steps
WHEN NOT EXISTS (
  SELECT 1 FROM f24_scope_bindings b JOIN owner_project p USING(owner_id,project_id)
  JOIN owner_workspace w ON w.owner_id=b.owner_id AND w.workspace_id=b.workspace_id
  WHERE b.scope=NEW.scope AND p.workspace_id=b.workspace_id AND p.retired=0 AND w.retired=0
)
BEGIN SELECT RAISE(ABORT,'F24 project unavailable'); END;
CREATE TRIGGER f24_trial_transition BEFORE UPDATE ON f24_trial_steps
WHEN NEW.scope<>OLD.scope OR NEW.campaign<>OLD.campaign OR NEW.sequence<>OLD.sequence
  OR NOT ((OLD.state=0 AND NEW.state IN (1,3,4)) OR (OLD.state=1 AND NEW.state IN (2,4))
          OR (OLD.state=4 AND NEW.state=3))
BEGIN SELECT RAISE(ABORT,'F24 trial transition unavailable'); END;
