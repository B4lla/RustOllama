"""Independent SQL guards for CAS lab v5. Written, not executed."""
import sqlite3
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2] / "crates/persistence/labs/f03"
HASH = "a" * 64
HEAD = "b" * 64
NEXT = "c" * 64

class SemanticCatalog(unittest.TestCase):
    def setUp(self):
        self.db = sqlite3.connect(":memory:")
        self.addCleanup(self.db.close)
        self.db.execute("PRAGMA foreign_keys=ON")
        for name in ("shared_cas.sql", "shared_cas_v2.sql", "shared_cas_v3.sql", "shared_cas_v4.sql", "shared_cas_v5.sql"):
            self.db.executescript((ROOT / name).read_text())
        self.db.execute("INSERT INTO cas_blob VALUES(?,4,1)", (HASH,))
        self.db.execute("INSERT INTO cas_ref VALUES('{}','model','a',?,1,NULL)", (HASH,))
        self.db.execute("INSERT INTO cas_catalog VALUES('{}',?,?,'{}',2,?,10)", (HASH,HASH,HEAD))

    def test_membership_prevents_retirement_and_replacement(self):
        self.db.execute("INSERT INTO cas_catalog_member VALUES('{}','model','a',?)", (HASH,))
        for stmt in ("UPDATE cas_ref SET retired_ms=11", "DELETE FROM cas_catalog_member",
                     "UPDATE cas_catalog_member SET ref_id='new'", "DELETE FROM cas_catalog",
                     "UPDATE cas_catalog SET activated_ms=12"):
            with self.assertRaises(sqlite3.IntegrityError):
                self.db.execute(stmt)
        with self.assertRaises(sqlite3.IntegrityError):
            self.db.execute("INSERT OR REPLACE INTO cas_catalog VALUES('{}',?,?,'{}',2,?,10)", (HASH,HASH,HEAD))

    def test_event_head_and_clock_guards(self):
        for gen,prev,at in ((4,HEAD,10),(3,None,10),(3,HEAD,9)):
            with self.assertRaises(sqlite3.IntegrityError):
                self.db.execute("INSERT INTO cas_catalog_event VALUES('{}',?,?,?,?, '{}')", (gen,prev,NEXT,at))
        self.db.execute("INSERT INTO cas_catalog_event VALUES('{}',3,?,?,11,'{}')", (HEAD,NEXT))
        with self.assertRaises(sqlite3.IntegrityError):
            self.db.execute("INSERT INTO cas_catalog_event VALUES('{}',4,?,?,12,'{}')", (HEAD,NEXT))
        self.db.execute("INSERT INTO cas_catalog_event VALUES('{}',4,?,?,12,'{}')", (NEXT,HEAD))
        with self.assertRaises(sqlite3.IntegrityError):
            self.db.execute("DELETE FROM cas_catalog_event")

    def test_missing_or_retired_member_rejected(self):
        with self.assertRaises(sqlite3.IntegrityError):
            self.db.execute("INSERT INTO cas_catalog_member VALUES('{}','model','missing',?)", (HASH,))
        self.db.execute("UPDATE cas_ref SET retired_ms=2")
        with self.assertRaises(sqlite3.IntegrityError):
            self.db.execute("INSERT INTO cas_catalog_member VALUES('{}','model','a',?)", (HASH,))

if __name__ == "__main__":
    unittest.main()
