"""Independent SQL contract for CAS lab v4. Written, not executed."""
import sqlite3
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2] / "crates/persistence/labs/f03"
HASH = "a" * 64
GRACE = 86400000

class RetiredGc(unittest.TestCase):
    def setUp(self):
        self.db = sqlite3.connect(":memory:")
        self.addCleanup(self.db.close)
        self.db.execute("PRAGMA foreign_keys=ON")
        for name in ("shared_cas.sql", "shared_cas_v2.sql", "shared_cas_v3.sql", "shared_cas_v4.sql"):
            self.db.executescript((ROOT / name).read_text())
        self.db.execute("INSERT INTO cas_blob VALUES(?,4,1)", (HASH,))
        self.db.execute("INSERT INTO cas_ref VALUES('{}','model','a',?,1,NULL)", (HASH,))

    def retire(self):
        self.db.execute("UPDATE cas_ref SET retired_ms=2")
        self.db.execute("UPDATE cas_maintenance SET observed_ms=?", (3+GRACE,))
        self.db.execute("INSERT INTO cas_mark VALUES(?,4,1,3)", (HASH,))

    def intent(self, at=3+GRACE):
        self.db.execute("INSERT INTO cas_recovery VALUES('gc',?,4,'retired',?,4,'prepared',?,?)", (HASH,HASH,at,at))

    def test_requires_retirement_and_grace(self):
        with self.assertRaises(sqlite3.IntegrityError):
            self.intent()
        self.retire()
        with self.assertRaises(sqlite3.IntegrityError):
            self.intent(2+GRACE)
        self.intent()
        self.assertEqual(self.db.execute("SELECT count(*) FROM cas_mark").fetchone(), (0,))

    def test_active_and_terminal_block_admission_and_preserve_rows(self):
        self.retire()
        self.intent()
        for phase in ("prepared","quarantined","purge_intent","completed"):
            if phase != "prepared":
                self.db.execute("UPDATE cas_recovery SET phase=?,updated_ms=updated_ms+1", (phase,))
            with self.assertRaises(sqlite3.IntegrityError):
                self.db.execute("INSERT INTO cas_ref VALUES('{}','attachment','new',?,4,NULL)", (HASH,))
            with self.assertRaises(sqlite3.IntegrityError):
                self.db.execute("INSERT INTO cas_reservation VALUES('{}','r','artifact','new',?,4,4,NULL,NULL)", (HASH,))
        self.assertEqual(self.db.execute("SELECT retired_ms FROM cas_ref").fetchone(), (2,))
        self.assertEqual(self.db.execute("SELECT count(*) FROM cas_blob").fetchone(), (1,))
        with self.assertRaises(sqlite3.IntegrityError):
            self.db.execute("DELETE FROM cas_recovery")
        with self.assertRaises(sqlite3.IntegrityError):
            self.db.execute("INSERT OR REPLACE INTO cas_recovery VALUES('gc',?,4,'retired',?,4,'prepared',?,?)", (HASH,HASH,3+GRACE,3+GRACE))

    def test_restored_bytes_allow_new_identity_not_old_tombstone(self):
        self.retire()
        self.intent()
        self.db.execute("UPDATE cas_recovery SET phase='quarantined',updated_ms=updated_ms+1")
        self.db.execute("UPDATE cas_recovery SET phase='restored',updated_ms=updated_ms+1")
        self.db.execute("INSERT INTO cas_ref VALUES('{}','attachment','new',?,4,NULL)", (HASH,))
        with self.assertRaises(sqlite3.IntegrityError):
            self.db.execute("UPDATE cas_ref SET retired_ms=NULL WHERE id='a'")

if __name__ == "__main__":
    unittest.main()
