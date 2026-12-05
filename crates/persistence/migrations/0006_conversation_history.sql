-- Local fixture history. IDs are labels, not authentication tokens.
CREATE TABLE conversation (
    owner_id TEXT NOT NULL CHECK(length(owner_id) BETWEEN 1 AND 128 AND owner_id NOT GLOB '*[^a-zA-Z0-9_-]*'),
    conversation_id TEXT NOT NULL CHECK(length(conversation_id) BETWEEN 1 AND 128 AND conversation_id NOT GLOB '*[^a-zA-Z0-9_-]*'),
    created_ms INTEGER NOT NULL CHECK(created_ms >= 0),
    deleted_ms INTEGER CHECK(deleted_ms >= created_ms),
    PRIMARY KEY(owner_id, conversation_id)
) STRICT;
CREATE TABLE conversation_message (
    owner_id TEXT NOT NULL,
    conversation_id TEXT NOT NULL,
    seq INTEGER NOT NULL CHECK(seq > 0),
    message_id TEXT NOT NULL CHECK(length(message_id) BETWEEN 1 AND 128 AND message_id NOT GLOB '*[^a-zA-Z0-9_-]*'),
    role TEXT NOT NULL CHECK(role IN ('user','assistant')),
    body TEXT NOT NULL CHECK(length(CAST(body AS BLOB)) BETWEEN 1 AND 65536),
    created_ms INTEGER NOT NULL CHECK(created_ms >= 0),
    PRIMARY KEY(owner_id, conversation_id, seq),
    UNIQUE(owner_id, conversation_id, message_id),
    FOREIGN KEY(owner_id, conversation_id) REFERENCES conversation(owner_id, conversation_id)
) STRICT;
CREATE TRIGGER message_live_conversation BEFORE INSERT ON conversation_message
WHEN NOT EXISTS (SELECT 1 FROM conversation WHERE owner_id=NEW.owner_id AND conversation_id=NEW.conversation_id AND deleted_ms IS NULL AND created_ms<=NEW.created_ms)
BEGIN SELECT RAISE(ABORT, 'conversation unavailable'); END;
CREATE TRIGGER conversation_tombstone AFTER UPDATE OF deleted_ms ON conversation
WHEN NEW.deleted_ms IS NOT NULL
BEGIN DELETE FROM conversation_message WHERE owner_id=NEW.owner_id AND conversation_id=NEW.conversation_id; END;
CREATE TRIGGER conversation_no_resurrection BEFORE UPDATE ON conversation
WHEN OLD.deleted_ms IS NOT NULL
BEGIN SELECT RAISE(ABORT, 'conversation retired'); END;
CREATE TRIGGER conversation_no_delete BEFORE DELETE ON conversation
BEGIN SELECT RAISE(ABORT, 'conversation identity retained'); END;
