-- Additive migration; no credentials, account identifiers or transcript contents.
-- Product policy constants are immutable in Rust. Only the requested autostart
-- preference is editable; saving it does not install or activate an OS service.
CREATE TABLE product_preference (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    autostart_requested INTEGER NOT NULL CHECK (autostart_requested IN (0,1))
) STRICT;
INSERT INTO product_preference VALUES (1,0);

-- Acknowledgements are owner/client/run specific, persisted only for existing
-- events. No implicit skip or cursor reset. Owner/client are not credentials.
CREATE TABLE event_cursor (
    owner_id TEXT NOT NULL,
    run_id TEXT NOT NULL,
    client_id TEXT NOT NULL CHECK (length(client_id) BETWEEN 1 AND 128 AND client_id NOT GLOB '*[^a-zA-Z0-9_-]*'),
    last_seq INTEGER NOT NULL CHECK (last_seq > 0),
    PRIMARY KEY (owner_id,run_id,client_id),
    FOREIGN KEY (owner_id,run_id,last_seq) REFERENCES run_event(owner_id,run_id,seq)
) STRICT;
