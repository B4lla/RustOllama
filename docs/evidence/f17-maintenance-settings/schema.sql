-- Staged migration fragment, not installed at runtime. Coordinate with PR #1
-- owner lifecycle, backup/restore and schema integrity allowlists.
CREATE TABLE owner_maintenance_settings(
 owner_id TEXT PRIMARY KEY NOT NULL,
 revision INTEGER NOT NULL CHECK(revision>0),
 autostart INTEGER NOT NULL CHECK(autostart IN (0,1)),
 tray INTEGER CHECK(tray IN (0,1))
) STRICT;
CREATE TRIGGER owner_maintenance_settings_insert_guard BEFORE INSERT ON owner_maintenance_settings
WHEN NEW.revision<>1 OR NOT EXISTS(SELECT 1 FROM local_owner WHERE owner_id=NEW.owner_id)
BEGIN SELECT RAISE(ABORT,'maintenance settings create unavailable'); END;
CREATE TRIGGER owner_maintenance_settings_update_guard BEFORE UPDATE ON owner_maintenance_settings
WHEN NEW.owner_id<>OLD.owner_id OR NEW.revision<>OLD.revision+1
 OR NOT EXISTS(SELECT 1 FROM local_owner WHERE owner_id=NEW.owner_id)
BEGIN SELECT RAISE(ABORT,'maintenance settings update unavailable'); END;
-- Owner removal must be coordinated with the authoritative owner lifecycle.
-- For now prevent revision reset by delete/reinsert.
CREATE TRIGGER owner_maintenance_settings_delete_guard BEFORE DELETE ON owner_maintenance_settings
BEGIN SELECT RAISE(ABORT,'maintenance settings delete requires owner lifecycle'); END;
