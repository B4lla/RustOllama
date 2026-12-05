-- A grant selects a consumer label and run under the bound local principal.
-- It is not a credential and cannot be reactivated after revocation.
CREATE TABLE replay_grant (
    owner_id TEXT NOT NULL,
    run_id TEXT NOT NULL,
    client_id TEXT NOT NULL CHECK (length(client_id) BETWEEN 1 AND 128 AND client_id NOT GLOB '*[^a-zA-Z0-9_-]*'),
    revoked INTEGER NOT NULL DEFAULT 0 CHECK (revoked IN (0,1)),
    PRIMARY KEY (owner_id,run_id,client_id),
    FOREIGN KEY (owner_id,run_id) REFERENCES run(owner_id,run_id)
) STRICT;
