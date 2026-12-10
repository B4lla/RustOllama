-- Staged only, coordinate PR #1 owner lifecycle/backup/schema allowlists.
CREATE TABLE owner_model_library(
 owner_id TEXT NOT NULL,
 library_id BLOB NOT NULL CHECK(length(library_id)=32 AND library_id<>zeroblob(32)),
 volume_id BLOB NOT NULL CHECK(length(volume_id)=32 AND volume_id<>zeroblob(32)),
 locator_id BLOB NOT NULL CHECK(length(locator_id)=32 AND locator_id<>zeroblob(32)),
 revision INTEGER NOT NULL CHECK(revision>0),
 max_store_bytes INTEGER NOT NULL CHECK(max_store_bytes>0),
 min_free_bytes INTEGER NOT NULL CHECK(min_free_bytes>0),
 inventory_limit INTEGER NOT NULL CHECK(inventory_limit BETWEEN 1 AND 32768),
 enabled INTEGER NOT NULL CHECK(enabled IN (0,1)),
 PRIMARY KEY(owner_id,library_id),
 UNIQUE(owner_id,volume_id),
 UNIQUE(owner_id,locator_id)
) STRICT;
CREATE TRIGGER owner_model_library_insert_guard BEFORE INSERT ON owner_model_library
WHEN NEW.revision<>1 OR NOT EXISTS(SELECT 1 FROM local_owner WHERE owner_id=NEW.owner_id)
 OR (SELECT count(*) FROM owner_model_library WHERE owner_id=NEW.owner_id)>=64
BEGIN SELECT RAISE(ABORT,'library registration unavailable'); END;
CREATE TRIGGER owner_model_library_update_guard BEFORE UPDATE ON owner_model_library
WHEN NEW.owner_id<>OLD.owner_id OR NEW.library_id<>OLD.library_id OR NEW.volume_id<>OLD.volume_id
 OR NEW.locator_id<>OLD.locator_id OR NEW.revision<>OLD.revision+1
 OR NOT EXISTS(SELECT 1 FROM local_owner WHERE owner_id=NEW.owner_id)
BEGIN SELECT RAISE(ABORT,'library update unavailable'); END;
CREATE TRIGGER owner_model_library_delete_guard BEFORE DELETE ON owner_model_library
BEGIN SELECT RAISE(ABORT,'library deletion requires owner lifecycle'); END;
