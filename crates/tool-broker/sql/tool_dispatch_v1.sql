-- Migration candidate. Apply only through the coordinated F01 migration plan.
CREATE TABLE tool_permission_v1 (
    owner TEXT NOT NULL,
    workspace TEXT NOT NULL,
    revision INTEGER NOT NULL CHECK (revision >= 0),
    rules TEXT NOT NULL CHECK (length(rules) <= 262144 AND json_valid(rules) AND json_type(rules) = 'array'),
    PRIMARY KEY (owner, workspace)
) STRICT;

CREATE TABLE tool_intent_v1 (
    fingerprint BLOB PRIMARY KEY NOT NULL CHECK (length(fingerprint) = 32),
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
