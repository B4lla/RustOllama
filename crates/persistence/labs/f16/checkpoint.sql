-- Isolated F16 checkpoint experiment, NOT a product migration.
-- Only install in a new disposable database after checking it is empty.
CREATE TABLE scheduler_lab_checkpoint (
    singleton INTEGER PRIMARY KEY CHECK (singleton=1),
    payload BLOB NOT NULL CHECK (length(payload) BETWEEN 1 AND 16777216)
) STRICT;
PRAGMA application_id=1381190722;
PRAGMA user_version=1;
