-- Separate notification consumer DB. Never apply to the scheduler DB.
PRAGMA application_id=1381191244;
PRAGMA user_version=1;
CREATE TABLE notice_origin (
    singleton INTEGER PRIMARY KEY CHECK(singleton=1),
    generation INTEGER NOT NULL CHECK(generation>0),
    digest BLOB NOT NULL CHECK(length(digest)=32)
) STRICT;
CREATE TABLE notice_delivery (
    start_generation INTEGER PRIMARY KEY CHECK(start_generation>0),
    end_generation INTEGER NOT NULL CHECK(end_generation>start_generation AND end_generation-start_generation<=16),
    end_digest BLOB NOT NULL CHECK(length(end_digest)=32),
    batch BLOB NOT NULL CHECK(length(batch) BETWEEN 1 AND 65536),
    status INTEGER NOT NULL CHECK(status BETWEEN 0 AND 5)
) STRICT;
CREATE TRIGGER notice_origin_no_update BEFORE UPDATE ON notice_origin BEGIN SELECT RAISE(ABORT,'origin immutable'); END;
CREATE TRIGGER notice_origin_no_delete BEFORE DELETE ON notice_origin BEGIN SELECT RAISE(ABORT,'origin retained'); END;
CREATE TRIGGER notice_delivery_no_delete BEFORE DELETE ON notice_delivery BEGIN SELECT RAISE(ABORT,'delivery retained'); END;
CREATE TRIGGER notice_delivery_transition BEFORE UPDATE ON notice_delivery
WHEN OLD.status<>0 OR NEW.status NOT BETWEEN 1 AND 4
 OR NEW.start_generation<>OLD.start_generation OR NEW.end_generation<>OLD.end_generation
 OR NEW.end_digest<>OLD.end_digest OR NEW.batch<>OLD.batch
BEGIN SELECT RAISE(ABORT,'invalid delivery transition'); END;
CREATE TRIGGER notice_delivery_append BEFORE INSERT ON notice_delivery
WHEN NEW.start_generation<>coalesce((SELECT max(end_generation) FROM notice_delivery),(SELECT generation FROM notice_origin WHERE singleton=1))
 OR NOT EXISTS(SELECT 1 FROM notice_origin WHERE singleton=1)
 OR EXISTS(SELECT 1 FROM notice_delivery WHERE status=0)
 OR (SELECT count(*) FROM notice_delivery)>=4096
 OR NEW.status NOT IN (0,5)
BEGIN SELECT RAISE(ABORT,'invalid delivery append'); END;
