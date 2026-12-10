"""Independent SQL boundary contracts for CAS lab v6. Not executed."""
import sqlite3
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2] / "crates/persistence/labs/f03"
HASH = "a" * 64
NEXT = "b" * 64
THIRD = "c" * 64

class Admission(unittest.TestCase):
    def setUp(self):
        self.db = sqlite3.connect(":memory:")
        self.addCleanup(self.db.close)
        self.db.execute("PRAGMA foreign_keys=ON")
        for version in range(1, 7):
            name = "shared_cas.sql" if version == 1 else f"shared_cas_v{version}.sql"
            self.db.executescript((ROOT / name).read_text())
        self.db.execute("INSERT INTO cas_catalog VALUES('{}',?,?,'{}',0,NULL,10)", (HASH,HASH))

    def insert(self, seq, gen, prev, hash_, at):
        self.db.execute("INSERT INTO cas_catalog_admission VALUES('{}',?,?,?,?,?,'{}')", (seq,gen,prev,hash_,at))

    def test_exact_head_and_sequence(self):
        for args in ((2,0,None,HASH,10),(1,1,None,HASH,10),(1,0,HASH,HASH,10),(1,0,None,HASH,9)):
            with self.assertRaises(sqlite3.IntegrityError):
                self.insert(*args)
        self.insert(1,0,None,HASH,11)
        with self.assertRaises(sqlite3.IntegrityError):
            self.insert(2,0,None,NEXT,12)
        self.insert(2,0,HASH,NEXT,12)
        self.assertEqual(self.db.execute("SELECT count(*) FROM cas_catalog_admission").fetchone(), (2,))

    def test_interleaving_and_clock(self):
        self.insert(1,0,None,HASH,12)
        with self.assertRaises(sqlite3.IntegrityError):
            self.db.execute("INSERT INTO cas_catalog_event VALUES('{}',1,NULL,?,11,'{}')", (NEXT,))
        self.db.execute("INSERT INTO cas_catalog_event VALUES('{}',1,NULL,?,13,'{}')", (NEXT,))
        with self.assertRaises(sqlite3.IntegrityError):
            self.insert(2,0,HASH,THIRD,14)
        with self.assertRaises(sqlite3.IntegrityError):
            self.insert(2,1,HASH,THIRD,12)
        self.insert(2,1,HASH,THIRD,14)

    def test_append_only(self):
        self.insert(1,0,None,HASH,11)
        for stmt in ("DELETE FROM cas_catalog_admission","UPDATE cas_catalog_admission SET recorded_ms=12"):
            with self.assertRaises(sqlite3.IntegrityError):
                self.db.execute(stmt)
        with self.assertRaises(sqlite3.IntegrityError):
            self.db.execute("INSERT OR REPLACE INTO cas_catalog_admission VALUES('{}',1,0,NULL,?,11,'{}')", (HASH,))

if __name__ == "__main__":
    unittest.main()
