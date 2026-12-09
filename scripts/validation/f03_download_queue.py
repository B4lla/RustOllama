"""Independent v9 SQL guard contracts; written, not executed."""
import sqlite3
import unittest
from pathlib import Path
ROOT = Path(__file__).resolve().parents[2] / "crates/persistence/labs/f03"
A, B, C = ("a"*64, "b"*64, "c"*64)

class Queue(unittest.TestCase):
    def setUp(self):
        self.db = sqlite3.connect(":memory:")
        self.addCleanup(self.db.close)
        self.db.execute("PRAGMA foreign_keys=ON")
        for v in range(1,10):
            p = "shared_cas.sql" if v == 1 else f"shared_cas_v{v}.sql"
            self.db.executescript((ROOT / p).read_text())
        self.db.execute("INSERT INTO cas_catalog VALUES('{}',?,?,'{}',0,NULL,1)", (A,A))
        for t in (B,C):
            self.db.execute("INSERT INTO cas_remote_transfer VALUES('{}',?,?,?,'{}',?,2,2,'active',NULL)", (t,A,A,A))
            self.db.execute("INSERT INTO cas_download_job VALUES('{}',?,10,100,3,3,1,'queued',0,NULL,NULL)", (t,))

    def test_single_running_and_revision(self):
        self.db.execute("UPDATE cas_download_job SET state='running',revision=2,updated_ms=4,claim_offset=0 WHERE transfer_id=?", (B,))
        with self.assertRaises(sqlite3.IntegrityError):
            self.db.execute("UPDATE cas_download_job SET state='running',revision=2,updated_ms=4,claim_offset=0 WHERE transfer_id=?", (C,))
        with self.assertRaises(sqlite3.IntegrityError):
            self.db.execute("UPDATE cas_download_job SET state='paused',claim_offset=NULL WHERE transfer_id=?", (B,))
        self.db.execute("UPDATE cas_download_job SET state='paused',revision=3,claim_offset=NULL WHERE transfer_id=?", (B,))

    def test_due_and_terminal_guards(self):
        self.db.execute("UPDATE cas_download_job SET state='running',revision=2,updated_ms=4,claim_offset=0 WHERE transfer_id=?", (B,))
        self.db.execute("UPDATE cas_download_job SET state='retry',revision=3,updated_ms=5,retries=1,next_ms=1005,claim_offset=NULL WHERE transfer_id=?", (B,))
        with self.assertRaises(sqlite3.IntegrityError):
            self.db.execute("UPDATE cas_download_job SET state='running',revision=4,updated_ms=1004,next_ms=NULL,claim_offset=0 WHERE transfer_id=?", (B,))
        with self.assertRaises(sqlite3.IntegrityError):
            self.db.execute("UPDATE cas_download_job SET state='cancelled',revision=4,next_ms=NULL WHERE transfer_id=?", (B,))
        self.db.execute("UPDATE cas_remote_transfer SET phase='abandoned',updated_ms=6 WHERE id=?", (B,))
        self.db.execute("UPDATE cas_download_job SET state='cancelled',revision=4,updated_ms=6,next_ms=NULL WHERE transfer_id=?", (B,))
        with self.assertRaises(sqlite3.IntegrityError):
            self.db.execute("UPDATE cas_download_job SET state='queued',revision=5 WHERE transfer_id=?", (B,))

    def test_no_replacement_or_budget_mutation(self):
        with self.assertRaises(sqlite3.IntegrityError):
            self.db.execute("INSERT OR REPLACE INTO cas_download_job VALUES('{}',?,10,100,3,3,1,'queued',0,NULL,NULL)", (B,))
        with self.assertRaises(sqlite3.IntegrityError):
            self.db.execute("UPDATE cas_download_job SET budget_bytes=1,revision=2,state='paused' WHERE transfer_id=?", (B,))
        with self.assertRaises(sqlite3.IntegrityError):
            self.db.execute("DELETE FROM cas_download_job")

if __name__ == "__main__":
    unittest.main()
