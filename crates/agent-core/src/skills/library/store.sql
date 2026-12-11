CREATE TABLE IF NOT EXISTS skill_state (
    owner TEXT NOT NULL CHECK(length(owner) BETWEEN 1 AND 128),
    workspace TEXT NOT NULL CHECK(length(workspace) BETWEEN 1 AND 128),
    format INTEGER NOT NULL CHECK(format = 1),
    generation INTEGER NOT NULL CHECK(generation >= 0),
    library_revision INTEGER NOT NULL CHECK(library_revision >= 0),
    library_hash BLOB NOT NULL CHECK(typeof(library_hash) = 'blob' AND length(library_hash) = 32),
    state_hash BLOB NOT NULL CHECK(typeof(state_hash) = 'blob' AND length(state_hash) = 32),
    library_bytes BLOB NOT NULL CHECK(typeof(library_bytes) = 'blob' AND length(library_bytes) BETWEEN 1 AND 50331648),
    command_bytes BLOB NOT NULL CHECK(typeof(command_bytes) = 'blob' AND length(command_bytes) BETWEEN 1 AND 524288),
    PRIMARY KEY(owner, workspace)
) STRICT;
