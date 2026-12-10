"""Independent v8 SQL guard contracts; written, not executed."""
import sqlite3
import unittest
from pathlib import Path
ROOT = Path(__file__).resolve().parents[2] / "crates/persistence/labs/f03"
A, B, C = ("a"*64, "b"*64, "c"*64)

class Transfers(unittest.TestCase):
    def setUp(self):
        self.db = sqlite3.connect(":memory:")
        self.addCleanup(self.db.close)
        self.db.execute("PRAGMA foreign_keys=ON")
        for v in range(1,9):
            p = "shared_cas.sql" if v == 1 else f"shared_cas_v{v}.sql"
            self.db.executescript((ROOT / p).read_text())
        self.db.execute("INSERT INTO cas_catalog VALUES('{}',?,?,'{}',0,NULL,1)", (A,A))

    def insert(self, activation=A):
        self.db.execute("INSERT INTO cas_remote_transfer VALUES('{}',?,?,?,'{}',?,2,2,'active',NULL)", (B,C,activation,A))

    def test_identity_immutable_and_no_revival(self):
        self.insert()
        for stmt in ("DELETE FROM cas_remote_transfer","UPDATE cas_remote_transfer SET created_ms=1",
                     "UPDATE cas_remote_transfer SET plan_sha256='"+A+"',phase='abandoned'"):
            with self.assertRaises(sqlite3.IntegrityError):
                self.db.execute(stmt)
        self.db.execute("UPDATE cas_remote_transfer SET phase='abandoned',updated_ms=3")
        with self.assertRaises(sqlite3.IntegrityError):
            self.db.execute("UPDATE cas_remote_transfer SET phase='active'")
        with self.assertRaises(sqlite3.IntegrityError):
            self.db.execute("INSERT OR REPLACE INTO cas_remote_transfer VALUES('{}',?,?,?,'{}',?,2,2,'active',NULL)", (B,C,A,A))

    def test_requires_catalog_activation_and_live_pair(self):
        with self.assertRaises(sqlite3.IntegrityError):
            self.insert(B)
        self.insert()
        with self.assertRaises(sqlite3.IntegrityError):
            self.db.execute("UPDATE cas_remote_transfer SET phase='published',manifest_id=?,updated_ms=3", (C,))

if __name__ == "__main__":
    unittest.main()
