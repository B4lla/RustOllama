-- Isolated F07 schema proposal/fixture. Do not apply to the F01 product
-- database until the single migration plan, inventory, tombstones, backup,
-- ACL and retention are reconciled. No automatic migration from the adapter.
CREATE TABLE context_checkpoint_v1 (
    owner TEXT NOT NULL,
    workspace TEXT NOT NULL,
    project TEXT NOT NULL,
    conversation TEXT NOT NULL,
    revision INTEGER NOT NULL CHECK (revision > 0),
    digest BLOB NOT NULL CHECK (length(digest) = 32),
    record BLOB NOT NULL CHECK (length(record) BETWEEN 1 AND 16777216),
    PRIMARY KEY (owner, workspace, project, conversation, revision)
) STRICT;

CREATE TABLE context_compaction_attempt_v1 (
    owner TEXT NOT NULL,
    workspace TEXT NOT NULL,
    project TEXT NOT NULL,
    conversation TEXT NOT NULL,
    revision INTEGER NOT NULL CHECK (revision > 0),
    snapshot BLOB NOT NULL CHECK (length(snapshot) = 32),
    turn INTEGER NOT NULL CHECK (turn > 0),
    automatic INTEGER NOT NULL CHECK (automatic IN (0,1)),
    PRIMARY KEY (owner, workspace, project, conversation, revision),
    UNIQUE (owner, workspace, project, conversation, snapshot)
) STRICT;

CREATE TABLE context_compaction_policy_v1 (
    owner TEXT NOT NULL,
    workspace TEXT NOT NULL,
    generation INTEGER NOT NULL CHECK (generation > 0),
    digest BLOB NOT NULL CHECK (length(digest) = 32),
    document BLOB NOT NULL CHECK (length(document) BETWEEN 1 AND 262144),
    PRIMARY KEY (owner, workspace)
) STRICT;

-- Scoped CAS of authenticated ciphertext. Keys live outside SQLite.
CREATE TABLE context_content_v1 (
    owner TEXT NOT NULL,
    workspace TEXT NOT NULL,
    project TEXT NOT NULL,
    conversation TEXT NOT NULL,
    digest BLOB NOT NULL CHECK (length(digest) = 32),
    plain_bytes INTEGER NOT NULL CHECK (plain_bytes BETWEEN 1 AND 8388608),
    sealed_bytes INTEGER NOT NULL CHECK (sealed_bytes BETWEEN 1 AND 16777216),
    sealed BLOB NOT NULL CHECK (length(sealed) = sealed_bytes),
    PRIMARY KEY (owner, workspace, project, conversation, digest)
) STRICT;
