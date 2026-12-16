-- Preserve exact locally declared capability revision for newly bound turns.
-- Pre-v45 turns have NULL: the original revision cannot be inferred safely.
ALTER TABLE provider_turn_binding ADD COLUMN capability_revision INTEGER CHECK(capability_revision>0);
CREATE TRIGGER provider_turn_capability_birth BEFORE INSERT ON provider_turn_binding
WHEN NEW.capability_revision IS NULL OR NOT EXISTS(
 SELECT 1 FROM provider_session_binding p
 JOIN provider_capability_revision c ON c.owner_id=p.owner_id AND c.account_id=p.account_id AND c.epoch=p.epoch
 WHERE p.owner_id=NEW.owner_id AND p.session_id=NEW.session_id
 AND c.revision_no=NEW.capability_revision
 AND c.revision_no=(SELECT max(x.revision_no) FROM provider_capability_revision x
 WHERE x.owner_id=c.owner_id AND x.account_id=c.account_id AND x.epoch=c.epoch)
 AND c.observed_ms<=NEW.created_ms AND (c.expires_ms IS NULL OR NEW.created_ms<c.expires_ms)
)
BEGIN SELECT RAISE(ABORT,'provider turn capability unavailable'); END;
-- Existing v22 immutable binding triggers also protect the new column.
