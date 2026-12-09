"""Independent SQL snapshot guards. Written, not executed."""
import sqlite3
import unittest
from pathlib import Path
ROOT = Path(__file__).resolve().parents[2] / "crates/persistence/labs/f03"
A, B = ("a"*64, "b"*64)

class Snapshots(unittest.TestCase):
    def setUp(self):
        self.db = sqlite3.connect(":memory:")
        self.addCleanup(self.db.close)
        self.db.execute("PRAGMA foreign_keys=ON")
        for v in range(1,11):
            p = "shared_cas.sql" if v == 1 else f"shared_cas_v{v}.sql"
            self.db.executescript((ROOT / p).read_text())
        self.db.execute("INSERT INTO cas_blob VALUES(?,3,1)", (A,))
        self.db.execute("INSERT INTO cas_ref VALUES('{}','attachment','a',?,1,NULL)", (A,))
        self.db.execute("INSERT INTO cas_snapshot VALUES('{}',?,'{}',2,NULL)", (B,))
        self.db.execute("INSERT INTO cas_snapshot_member VALUES('{}',?,'attachment','a',?)", (B,A))

    def test_protect_release_and_history(self):
        with self.assertRaises(sqlite3.IntegrityError):
            self.db.execute("UPDATE cas_ref SET retired_ms=3")
        self.db.execute("UPDATE cas_snapshot SET released_ms=4")
        with self.assertRaises(sqlite3.IntegrityError):
            self.db.execute("UPDATE cas_ref SET retired_ms=3")
        self.db.execute("UPDATE cas_ref SET retired_ms=5")
        for stmt in ("DELETE FROM cas_snapshot_member","DELETE FROM cas_snapshot","UPDATE cas_snapshot SET released_ms=NULL"):
            with self.assertRaises(sqlite3.IntegrityError):
                self.db.execute(stmt)

    def test_no_replacement_or_other_scope(self):
        with self.assertRaises(sqlite3.IntegrityError):
            self.db.execute("INSERT OR REPLACE INTO cas_snapshot VALUES('{}',?,'{}',2,NULL)", (B,))
        with self.assertRaises(sqlite3.IntegrityError):
            self.db.execute("INSERT OR REPLACE INTO cas_snapshot_member VALUES('{}',?,'attachment','a',?)", (B,A))
        with self.assertRaises(sqlite3.IntegrityError):
            self.db.execute("INSERT INTO cas_snapshot_member VALUES(?,?,'attachment','a',?)", ('{"other":1}',B,A))

if __name__ == "__main__":
    unittest.main()
