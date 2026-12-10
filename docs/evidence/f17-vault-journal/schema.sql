-- Staged only. Coordinate owner lifecycle and backup exclusion with PR #1.
-- This table contains opaque custody metadata only; never token bytes.
CREATE TABLE connector_vault_custody(
 owner_id TEXT NOT NULL,
 locator BLOB NOT NULL CHECK(length(locator)=32 AND locator<>zeroblob(32)),
 slot BLOB NOT NULL CHECK(length(slot)=32 AND slot<>zeroblob(32)),
 record BLOB NOT NULL CHECK(length(record)=32 AND record<>zeroblob(32)),
 revision INTEGER NOT NULL CHECK(revision>0),
 state INTEGER NOT NULL CHECK(state BETWEEN 1 AND 6),
 request BLOB NOT NULL CHECK(length(request)=32 AND request<>zeroblob(32)),
 issued_ms INTEGER NOT NULL CHECK(issued_ms>0),
 deadline_ms INTEGER NOT NULL CHECK(deadline_ms>issued_ms AND deadline_ms-issued_ms<=60000),
 token_expires_ms INTEGER NOT NULL CHECK(token_expires_ms>0),
 observed_ms INTEGER NOT NULL CHECK(observed_ms>=issued_ms),
 PRIMARY KEY(owner_id,locator),
 UNIQUE(locator)
) STRICT;
-- Only one live or uncertain locator per exact stable account slot.
CREATE UNIQUE INDEX connector_vault_active_slot ON connector_vault_custody(owner_id,slot) WHERE state<>6;
CREATE TABLE connector_vault_intent_history(
 owner_id TEXT NOT NULL,
 request BLOB NOT NULL CHECK(length(request)=32 AND request<>zeroblob(32)),
 locator BLOB NOT NULL CHECK(length(locator)=32 AND locator<>zeroblob(32)),
 operation INTEGER NOT NULL CHECK(operation IN (1,3,4)),
 PRIMARY KEY(owner_id,request),
 UNIQUE(request)
) STRICT;
CREATE TRIGGER connector_vault_custody_insert_guard BEFORE INSERT ON connector_vault_custody
WHEN NEW.revision<>1 OR NEW.state<>1 OR NEW.observed_ms>=NEW.deadline_ms
 OR NEW.deadline_ms>NEW.token_expires_ms
 OR NOT EXISTS(SELECT 1 FROM local_owner WHERE owner_id=NEW.owner_id)
 OR NOT EXISTS(SELECT 1 FROM connector_vault_intent_history h WHERE h.owner_id=NEW.owner_id AND h.locator=NEW.locator AND h.request=NEW.request AND h.operation=1)
 OR (SELECT count(*) FROM connector_vault_custody WHERE owner_id=NEW.owner_id)>=4096
BEGIN SELECT RAISE(ABORT,'vault custody unavailable'); END;
CREATE TRIGGER connector_vault_custody_update_guard BEFORE UPDATE ON connector_vault_custody
WHEN NEW.owner_id<>OLD.owner_id OR NEW.locator<>OLD.locator OR NEW.slot<>OLD.slot OR NEW.record<>OLD.record
 OR NEW.token_expires_ms<>OLD.token_expires_ms OR NEW.revision<>OLD.revision+1 OR NEW.observed_ms<OLD.observed_ms
 OR NOT EXISTS(SELECT 1 FROM local_owner WHERE owner_id=NEW.owner_id)
 OR NOT (
  (OLD.state IN(1,3,4) AND NEW.state IN(2,5,6)
    AND ((OLD.state=1 AND NEW.state IN(2,5)) OR (OLD.state IN(3,4) AND NEW.state IN(5,6)))
    AND NEW.request=OLD.request AND NEW.issued_ms=OLD.issued_ms AND NEW.deadline_ms=OLD.deadline_ms
    AND (NEW.state=5 OR NEW.observed_ms<NEW.deadline_ms))
  OR (OLD.state IN(2,5) AND NEW.state IN(3,4)
    AND (OLD.state=2 OR NEW.state=4)
    AND NEW.request<>OLD.request AND NEW.issued_ms>=OLD.observed_ms AND NEW.observed_ms<NEW.deadline_ms
    AND (NEW.state=4 OR NEW.deadline_ms<=NEW.token_expires_ms)
    AND EXISTS(SELECT 1 FROM connector_vault_intent_history h WHERE h.owner_id=NEW.owner_id AND h.locator=NEW.locator AND h.request=NEW.request AND h.operation=NEW.state))
  OR (OLD.state=2 AND NEW.state=5 AND NEW.request=OLD.request AND NEW.issued_ms=OLD.issued_ms AND NEW.deadline_ms=OLD.deadline_ms)
 )
BEGIN SELECT RAISE(ABORT,'vault custody transition unavailable'); END;
CREATE TRIGGER connector_vault_custody_delete_guard BEFORE DELETE ON connector_vault_custody
BEGIN SELECT RAISE(ABORT,'vault custody deletion requires owner lifecycle'); END;
CREATE TRIGGER connector_vault_intent_insert_guard BEFORE INSERT ON connector_vault_intent_history
WHEN NOT EXISTS(SELECT 1 FROM local_owner WHERE owner_id=NEW.owner_id)
 OR (SELECT count(*) FROM connector_vault_intent_history WHERE owner_id=NEW.owner_id)>=16384
BEGIN SELECT RAISE(ABORT,'vault intent unavailable'); END;
CREATE TRIGGER connector_vault_intent_update_guard BEFORE UPDATE ON connector_vault_intent_history
BEGIN SELECT RAISE(ABORT,'vault intent immutable'); END;
CREATE TRIGGER connector_vault_intent_delete_guard BEFORE DELETE ON connector_vault_intent_history
BEGIN SELECT RAISE(ABORT,'vault intent deletion requires owner lifecycle'); END;
