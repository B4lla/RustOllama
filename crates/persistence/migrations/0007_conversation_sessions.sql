-- Offline logical sessions; not a runtime lease or evidence of active execution.
CREATE TABLE conversation_session (
    owner_id TEXT NOT NULL,
    session_id TEXT NOT NULL CHECK(length(session_id) BETWEEN 1 AND 128 AND session_id NOT GLOB '*[^a-zA-Z0-9_-]*'),
    conversation_id TEXT NOT NULL,
    created_ms INTEGER NOT NULL CHECK(created_ms >= 0),
    closed_ms INTEGER CHECK(closed_ms >= created_ms),
    PRIMARY KEY(owner_id, session_id),
    FOREIGN KEY(owner_id, conversation_id) REFERENCES conversation(owner_id, conversation_id)
) STRICT;
CREATE INDEX conversation_session_chat ON conversation_session(owner_id, conversation_id, closed_ms);
CREATE TRIGGER session_live_chat BEFORE INSERT ON conversation_session
WHEN NEW.closed_ms IS NOT NULL OR NOT EXISTS (
    SELECT 1 FROM conversation WHERE owner_id=NEW.owner_id AND conversation_id=NEW.conversation_id
    AND deleted_ms IS NULL AND created_ms<=NEW.created_ms
)
BEGIN SELECT RAISE(ABORT, 'session unavailable'); END;
CREATE TRIGGER session_close_only BEFORE UPDATE ON conversation_session
WHEN OLD.closed_ms IS NOT NULL OR NEW.closed_ms IS NULL
    OR NEW.owner_id<>OLD.owner_id OR NEW.session_id<>OLD.session_id
    OR NEW.conversation_id<>OLD.conversation_id OR NEW.created_ms<>OLD.created_ms
BEGIN SELECT RAISE(ABORT, 'invalid session transition'); END;
CREATE TRIGGER session_no_delete BEFORE DELETE ON conversation_session
BEGIN SELECT RAISE(ABORT, 'session identity retained'); END;
CREATE TRIGGER conversation_open_session_guard BEFORE UPDATE OF deleted_ms ON conversation
WHEN NEW.deleted_ms IS NOT NULL AND EXISTS (
    SELECT 1 FROM conversation_session WHERE owner_id=OLD.owner_id AND conversation_id=OLD.conversation_id AND closed_ms IS NULL
)
BEGIN SELECT RAISE(ABORT, 'conversation has open session'); END;
CREATE TRIGGER conversation_session_time_guard BEFORE UPDATE OF deleted_ms ON conversation
WHEN NEW.deleted_ms IS NOT NULL AND EXISTS (
    SELECT 1 FROM conversation_session WHERE owner_id=OLD.owner_id AND conversation_id=OLD.conversation_id AND closed_ms>NEW.deleted_ms
)
BEGIN SELECT RAISE(ABORT, 'conversation deletion predates session close'); END;
