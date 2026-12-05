-- F01-R4: explicit local Linux owner binding, no automatic import or rebinding.
-- The UID is an OS principal identifier, not a credential. Only the authenticated
-- daemon may use this mapping; restored databases do not authorize a new UID.
CREATE TABLE local_owner (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    linux_uid INTEGER NOT NULL CHECK (linux_uid BETWEEN 0 AND 4294967295),
    owner_id TEXT NOT NULL CHECK (length(owner_id) BETWEEN 1 AND 128 AND owner_id NOT GLOB '*[^a-zA-Z0-9_-]*')
) STRICT;
