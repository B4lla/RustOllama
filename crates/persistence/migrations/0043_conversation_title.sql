-- Titles are user data, not IDs, and are removed with conversation content.
CREATE TABLE conversation_title (
 owner_id TEXT NOT NULL,
 conversation_id TEXT NOT NULL,
 title TEXT NOT NULL CHECK(
  length(CAST(title AS BLOB)) BETWEEN 1 AND 256
  AND title=trim(title)
  AND instr(title,char(0))=0
  AND title NOT GLOB ('*[' || char(1) || '-' || char(31) || char(127) || '-' || char(159) || ']*')),
 PRIMARY KEY(owner_id,conversation_id),
 FOREIGN KEY(owner_id,conversation_id) REFERENCES conversation(owner_id,conversation_id)
) STRICT;

CREATE TRIGGER conversation_title_live_insert BEFORE INSERT ON conversation_title WHEN NOT EXISTS (
 SELECT 1 FROM conversation WHERE owner_id=NEW.owner_id AND conversation_id=NEW.conversation_id AND deleted_ms IS NULL)
BEGIN SELECT RAISE(ABORT,'conversation unavailable'); END;

CREATE TRIGGER conversation_title_live_update BEFORE UPDATE ON conversation_title
WHEN NEW.owner_id<>OLD.owner_id OR NEW.conversation_id<>OLD.conversation_id OR NOT EXISTS (
 SELECT 1 FROM conversation WHERE owner_id=OLD.owner_id AND conversation_id=OLD.conversation_id AND deleted_ms IS NULL)
BEGIN SELECT RAISE(ABORT,'conversation unavailable'); END;

CREATE TRIGGER conversation_title_tombstone AFTER UPDATE OF deleted_ms ON conversation WHEN NEW.deleted_ms IS NOT NULL
BEGIN DELETE FROM conversation_title WHERE owner_id=NEW.owner_id AND conversation_id=NEW.conversation_id; END;
