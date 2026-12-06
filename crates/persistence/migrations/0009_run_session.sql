-- A run may be born linked to one logical session; historical runs stay unlinked.
CREATE TABLE run_session (
 owner_id TEXT NOT NULL,
 run_id TEXT NOT NULL,
 session_id TEXT NOT NULL,
 PRIMARY KEY(owner_id,run_id),
 FOREIGN KEY(owner_id,run_id) REFERENCES run(owner_id,run_id),
 FOREIGN KEY(owner_id,session_id) REFERENCES conversation_session(owner_id,session_id)
) STRICT;
CREATE INDEX run_session_parent ON run_session(owner_id,session_id,run_id);
CREATE TRIGGER run_session_birth BEFORE INSERT ON run_session
WHEN EXISTS (SELECT 1 FROM run_session WHERE owner_id=NEW.owner_id AND run_id=NEW.run_id)
 OR EXISTS (SELECT 1 FROM run_event WHERE owner_id=NEW.owner_id AND run_id=NEW.run_id)
 OR NOT EXISTS (
 SELECT 1 FROM run r JOIN conversation_session s ON s.owner_id=r.owner_id
 JOIN conversation c ON c.owner_id=s.owner_id AND c.conversation_id=s.conversation_id
 WHERE r.owner_id=NEW.owner_id AND r.run_id=NEW.run_id AND s.session_id=NEW.session_id
 AND r.state='queued' AND r.last_seq=1 AND r.created_ms>=s.created_ms
 AND s.closed_ms IS NULL AND c.deleted_ms IS NULL)
BEGIN SELECT RAISE(ABORT,'run binding unavailable'); END;
CREATE TRIGGER run_session_no_update BEFORE UPDATE ON run_session
BEGIN SELECT RAISE(ABORT,'run binding immutable'); END;
CREATE TRIGGER run_session_no_delete BEFORE DELETE ON run_session
BEGIN SELECT RAISE(ABORT,'run binding retained'); END;
CREATE TRIGGER session_run_close_guard BEFORE UPDATE OF closed_ms ON conversation_session
WHEN NEW.closed_ms IS NOT NULL AND EXISTS (
 SELECT 1 FROM run_session b JOIN run r USING(owner_id,run_id)
 WHERE b.owner_id=OLD.owner_id AND b.session_id=OLD.session_id
 AND (r.state NOT IN ('completed','failed','cancelled','interrupted') OR r.last_ms>NEW.closed_ms))
BEGIN SELECT RAISE(ABORT,'session has unfinished run or later event'); END;
