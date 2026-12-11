-- Staged, not a numbered migration. Coordinate PR #1/PR #13.
-- These are restrictive owner preferences, never positive grants.
CREATE TABLE owner_operational_settings(
 owner_id TEXT PRIMARY KEY NOT NULL,
 revision INTEGER NOT NULL CHECK(revision>0),
 ask_mask INTEGER NOT NULL CHECK(ask_mask BETWEEN 0 AND 127),
 terminal_ms INTEGER NOT NULL CHECK(terminal_ms BETWEEN 1 AND 120000),
 terminal_bytes INTEGER NOT NULL CHECK(terminal_bytes BETWEEN 1 AND 1048576),
 browser_redirects INTEGER NOT NULL CHECK(browser_redirects BETWEEN 0 AND 10),
 browser_wire INTEGER NOT NULL CHECK(browser_wire BETWEEN 1 AND 16777216),
 browser_decoded INTEGER NOT NULL CHECK(browser_decoded BETWEEN 1 AND 16777216)
) STRICT;
CREATE TRIGGER owner_operational_settings_insert_guard BEFORE INSERT ON owner_operational_settings
WHEN NEW.revision<>1 OR NOT EXISTS(SELECT 1 FROM local_owner WHERE owner_id=NEW.owner_id)
BEGIN SELECT RAISE(ABORT,'operational settings unavailable'); END;
CREATE TRIGGER owner_operational_settings_update_guard BEFORE UPDATE ON owner_operational_settings
WHEN NEW.owner_id<>OLD.owner_id OR NEW.revision<>OLD.revision+1
 OR NOT EXISTS(SELECT 1 FROM local_owner WHERE owner_id=NEW.owner_id)
BEGIN SELECT RAISE(ABORT,'operational settings update unavailable'); END;
CREATE TRIGGER owner_operational_settings_delete_guard BEFORE DELETE ON owner_operational_settings
BEGIN SELECT RAISE(ABORT,'operational settings deletion requires owner lifecycle'); END;
