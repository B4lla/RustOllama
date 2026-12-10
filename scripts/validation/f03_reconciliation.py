"""Independent SQL guards, written not executed."""
import sqlite3
import unittest
from pathlib import Path
ROOT = Path(__file__).resolve().parents[2] / "crates/persistence/labs/f03"
A, B, C = ("a"*64, "b"*64, "c"*64)

class Reconciliation(unittest.TestCase):
    def setUp(self):
        self.db = sqlite3.connect(":memory:")
        self.addCleanup(self.db.close)
        self.db.execute("PRAGMA foreign_keys=ON")
        for v in range(1,8):
            p = "shared_cas.sql" if v == 1 else f"shared_cas_v{v}.sql"
            self.db.executescript((ROOT / p).read_text())
        self.db.execute("INSERT INTO cas_catalog VALUES('{}',?,?,'{}',0,NULL,1)", (A,A))
        self.db.execute("INSERT INTO cas_catalog_event VALUES('{}',1,NULL,?,2,'{}')", (B,))
        self.db.execute("INSERT INTO cas_catalog_event VALUES('{}',2,?,?,3,'{}')", (B,C))

    def test_receipt_requires_existing_nonoverlapping_tail(self):
        for first,last in ((1,1),(2,3)):
            with self.assertRaises(sqlite3.IntegrityError):
                self.db.execute("INSERT INTO cas_catalog_reconcile VALUES('{}',?,?,?,?,'{}')", (A,first,last,B))
        self.db.execute("INSERT INTO cas_catalog_reconcile VALUES('{}',?,1,2,?,'{}')", (A,B))
        with self.assertRaises(sqlite3.IntegrityError):
            self.db.execute("INSERT INTO cas_catalog_reconcile VALUES('{}',?,2,2,?,'{}')", (C,B))
        with self.assertRaises(sqlite3.IntegrityError):
            self.db.execute("DELETE FROM cas_catalog_reconcile")

    def test_selection_chain_and_clock(self):
        for seq,prev in ((2,None),(1,A)):
            with self.assertRaises(sqlite3.IntegrityError):
                self.db.execute("INSERT INTO cas_library_selection VALUES('{}',?,?,?,5,'{}')", (seq,prev,A))
        self.db.execute("INSERT INTO cas_library_selection VALUES('{}',1,NULL,?,5,'{}')", (A,))
        with self.assertRaises(sqlite3.IntegrityError):
            self.db.execute("INSERT INTO cas_library_selection VALUES('{}',2,?,?,4,'{}')", (A,B))
        self.db.execute("INSERT INTO cas_library_selection VALUES('{}',2,?,?,5,'{}')", (A,B))

    def test_selection_immutable(self):
        self.db.execute("INSERT INTO cas_library_selection VALUES('{}',1,NULL,?,5,'{}')", (A,))
        for stmt in ("DELETE FROM cas_library_selection","UPDATE cas_library_selection SET recorded_ms=6"):
            with self.assertRaises(sqlite3.IntegrityError):
                self.db.execute(stmt)
        with self.assertRaises(sqlite3.IntegrityError):
            self.db.execute("INSERT OR REPLACE INTO cas_library_selection VALUES('{}',1,NULL,?,6,'{}')", (A,))

if __name__ == "__main__":
    unittest.main()
