-- Migration candidate. Apply only through the coordinated F01 migration plan.
CREATE TABLE tool_permission_v1 (
    owner TEXT NOT NULL,
    workspace TEXT NOT NULL,
    revision INTEGER NOT NULL CHECK (revision >= 0),
    rules TEXT NOT NULL CHECK (length(rules) <= 262144 AND json_valid(rules) AND json_type(rules) = 'array'),
    PRIMARY KEY (owner, workspace)
) STRICT;

CREATE TABLE tool_intent_v1 (
    sequence INTEGER PRIMARY KEY AUTOINCREMENT,
    fingerprint BLOB UNIQUE NOT NULL CHECK (length(fingerprint) = 32),
    owner TEXT NOT NULL,
    workspace TEXT NOT NULL,
    project TEXT NOT NULL,
    conversation TEXT NOT NULL CHECK (length(conversation) BETWEEN 1 AND 128),
    run TEXT NOT NULL,
    call_id INTEGER NOT NULL CHECK (call_id BETWEEN 1 AND 128),
    revision INTEGER NOT NULL CHECK (revision > 0),
    intent TEXT NOT NULL CHECK (length(intent) <= 8192 AND json_valid(intent) AND json_type(intent) = 'array'),
    outcome TEXT CHECK (outcome IN ('completed','failed_clean','cancelled_clean','ambiguous')),
    evidence TEXT,
    output_hash BLOB,
    output_bytes INTEGER,
    FOREIGN KEY (owner, workspace) REFERENCES tool_permission_v1(owner, workspace),
    CHECK (
        (outcome IS NULL AND evidence IS NULL AND output_hash IS NULL AND output_bytes IS NULL)
        OR (outcome IS NOT NULL AND evidence IS NOT NULL AND length(evidence) BETWEEN 1 AND 128
            AND output_hash IS NOT NULL AND length(output_hash) = 32
            AND output_bytes IS NOT NULL AND output_bytes BETWEEN 0 AND 262144
            AND (outcome <> 'ambiguous' OR (output_bytes = 0 AND output_hash = zeroblob(32))))
    )
) STRICT;

CREATE UNIQUE INDEX tool_intent_v1_unresolved
    ON tool_intent_v1(owner, workspace, project, conversation) WHERE outcome IS NULL;
CREATE UNIQUE INDEX tool_intent_v1_evidence
    ON tool_intent_v1(owner, workspace, evidence) WHERE evidence IS NOT NULL;

-- Append-only intent/terminal metadata; no in-place identity changes or replay.
CREATE INDEX tool_intent_v1_history ON tool_intent_v1(owner, workspace, project, conversation, sequence);
CREATE TRIGGER tool_permission_v1_insert BEFORE INSERT ON tool_permission_v1
WHEN NEW.revision != 0 OR json_array_length(NEW.rules) != 0 OR EXISTS (
    SELECT 1 FROM tool_permission_v1 WHERE owner=NEW.owner AND workspace=NEW.workspace)
BEGIN SELECT RAISE(ABORT, 'invalid policy provisioning'); END;
CREATE TRIGGER tool_permission_v1_update BEFORE UPDATE ON tool_permission_v1
WHEN NEW.owner IS NOT OLD.owner OR NEW.workspace IS NOT OLD.workspace
    OR NEW.revision != OLD.revision + 1
BEGIN SELECT RAISE(ABORT, 'invalid policy transition'); END;
CREATE TRIGGER tool_permission_v1_no_delete BEFORE DELETE ON tool_permission_v1
BEGIN SELECT RAISE(ABORT, 'policy deletion prohibited'); END;
CREATE TRIGGER tool_intent_v1_insert BEFORE INSERT ON tool_intent_v1
WHEN NEW.outcome IS NOT NULL OR NEW.revision IS NOT (
    SELECT revision FROM tool_permission_v1 WHERE owner=NEW.owner AND workspace=NEW.workspace)
    OR EXISTS (SELECT 1 FROM tool_intent_v1 WHERE fingerprint=NEW.fingerprint OR sequence=NEW.sequence)
    OR EXISTS (SELECT 1 FROM tool_intent_v1 WHERE owner=NEW.owner AND workspace=NEW.workspace
        AND project=NEW.project AND conversation=NEW.conversation AND outcome IS NULL)
BEGIN SELECT RAISE(ABORT, 'invalid intent admission'); END;
CREATE TRIGGER tool_intent_v1_update BEFORE UPDATE ON tool_intent_v1
WHEN OLD.outcome IS NOT NULL OR NEW.outcome IS NULL
    OR NEW.sequence IS NOT OLD.sequence OR NEW.fingerprint IS NOT OLD.fingerprint
    OR NEW.owner IS NOT OLD.owner OR NEW.workspace IS NOT OLD.workspace
    OR NEW.project IS NOT OLD.project OR NEW.conversation IS NOT OLD.conversation
    OR NEW.run IS NOT OLD.run OR NEW.call_id IS NOT OLD.call_id
    OR NEW.revision IS NOT OLD.revision OR NEW.intent IS NOT OLD.intent
    OR EXISTS (SELECT 1 FROM tool_intent_v1 WHERE owner=NEW.owner AND workspace=NEW.workspace AND evidence=NEW.evidence)
    OR (NEW.outcome != 'ambiguous' AND NEW.revision IS NOT (
        SELECT revision FROM tool_permission_v1 WHERE owner=NEW.owner AND workspace=NEW.workspace))
BEGIN SELECT RAISE(ABORT, 'invalid terminal transition'); END;
CREATE TRIGGER tool_intent_v1_no_delete BEFORE DELETE ON tool_intent_v1
BEGIN SELECT RAISE(ABORT, 'intent deletion prohibited'); END;
