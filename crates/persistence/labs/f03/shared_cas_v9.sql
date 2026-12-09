-- Opt-in manager for explicit remote attempts. No implicit queueing of v8 rows.
CREATE TABLE cas_download_job(
    scope TEXT NOT NULL,
    transfer_id TEXT NOT NULL,
    priority INTEGER NOT NULL CHECK(priority BETWEEN 0 AND 100),
    budget_bytes INTEGER NOT NULL CHECK(budget_bytes>0),
    created_ms INTEGER NOT NULL CHECK(created_ms>=0),
    updated_ms INTEGER NOT NULL CHECK(updated_ms>=created_ms),
    revision INTEGER NOT NULL CHECK(revision>=1),
    state TEXT NOT NULL CHECK(state IN ('queued','running','retry','paused','ready','blocked','published','cancelled')),
    retries INTEGER NOT NULL CHECK(retries BETWEEN 0 AND 3),
    next_ms INTEGER CHECK(next_ms>=updated_ms),
    claim_offset INTEGER CHECK(claim_offset>=0),
    CHECK((state='retry')=(next_ms IS NOT NULL)),
    CHECK((state='running')=(claim_offset IS NOT NULL)),
    PRIMARY KEY(scope,transfer_id),
    FOREIGN KEY(scope,transfer_id) REFERENCES cas_remote_transfer(scope,id)
) STRICT, WITHOUT ROWID;
CREATE UNIQUE INDEX cas_download_one_running ON cas_download_job((1)) WHERE state='running';
CREATE TRIGGER cas_download_job_insert BEFORE INSERT ON cas_download_job
WHEN NEW.state NOT IN ('queued','ready') OR NEW.revision<>1 OR NEW.retries<>0 OR NEW.updated_ms<>NEW.created_ms
 OR EXISTS(SELECT 1 FROM cas_download_job WHERE scope=NEW.scope AND transfer_id=NEW.transfer_id)
 OR NOT EXISTS(SELECT 1 FROM cas_remote_transfer t WHERE t.scope=NEW.scope AND t.id=NEW.transfer_id
     AND t.phase='active' AND t.created_ms<=NEW.created_ms)
BEGIN SELECT RAISE(ABORT,'invalid download job'); END;
CREATE TRIGGER cas_download_job_no_delete BEFORE DELETE ON cas_download_job
BEGIN SELECT RAISE(ABORT,'download history retained'); END;
CREATE TRIGGER cas_download_job_transition BEFORE UPDATE ON cas_download_job
WHEN NEW.scope<>OLD.scope OR NEW.transfer_id<>OLD.transfer_id OR NEW.priority<>OLD.priority
 OR NEW.budget_bytes<>OLD.budget_bytes OR NEW.created_ms<>OLD.created_ms
 OR NEW.revision<>OLD.revision+1 OR NEW.updated_ms<OLD.updated_ms
 OR OLD.state IN ('published','cancelled')
 OR NOT (
    (NEW.state='published' AND EXISTS(SELECT 1 FROM cas_remote_transfer t WHERE t.scope=OLD.scope AND t.id=OLD.transfer_id AND t.phase='published'))
    OR (NEW.state='cancelled' AND EXISTS(SELECT 1 FROM cas_remote_transfer t WHERE t.scope=OLD.scope AND t.id=OLD.transfer_id AND t.phase='abandoned'))
    OR (EXISTS(SELECT 1 FROM cas_remote_transfer t WHERE t.scope=OLD.scope AND t.id=OLD.transfer_id AND t.phase='active')
      AND (
        (OLD.state IN ('queued','retry') AND NEW.state IN ('running','paused','ready','blocked'))
        OR (OLD.state='running' AND NEW.state IN ('queued','retry','paused','ready','blocked'))
        OR (OLD.state IN ('paused','blocked') AND NEW.state IN ('queued','ready','paused'))
        OR (OLD.state='ready' AND NEW.state IN ('paused','blocked'))
      )
      AND (OLD.state<>'retry' OR NEW.state<>'running' OR NEW.updated_ms>=OLD.next_ms)
    )
 )
BEGIN SELECT RAISE(ABORT,'invalid download job transition'); END;
PRAGMA user_version=9;
