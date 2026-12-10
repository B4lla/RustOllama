"""Independent tests for the isolated F16 SQL checkpoint."""
from contextlib import closing
from pathlib import Path
import sqlite3
import tempfile
import unittest

SCHEMA = Path(__file__).resolve().parents[2] / "crates/persistence/labs/f16/checkpoint.sql"
INSERT = "INSERT INTO scheduler_lab_checkpoint VALUES(1,?) ON CONFLICT(singleton) DO NOTHING"
CAS = "UPDATE scheduler_lab_checkpoint SET payload=? WHERE singleton=1 AND payload=?"

class CheckpointContract(unittest.TestCase):
    def test_compare_and_swap_after_reopen(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "lab.sqlite3"
            a = sqlite3.connect(path)
            b = sqlite3.connect(path)
            try:
                a.executescript(SCHEMA.read_text(encoding="utf-8"))
                self.assertEqual(a.execute("PRAGMA application_id").fetchone(), (0x52534c42,))
                self.assertEqual(a.execute("PRAGMA user_version").fetchone(), (1,))
                self.assertEqual(a.execute(INSERT, (b"first",)).rowcount, 1)
                a.commit()
                self.assertEqual(b.execute(INSERT, (b"duplicate",)).rowcount, 0)
                b.commit()
                self.assertEqual(a.execute(CAS, (b"second", b"first")).rowcount, 1)
                a.commit()
                self.assertEqual(b.execute(CAS, (b"stale", b"first")).rowcount, 0)
                b.commit()
            finally:
                a.close()
                b.close()
            with closing(sqlite3.connect(path)) as c:
                self.assertEqual(c.execute("SELECT payload FROM scheduler_lab_checkpoint").fetchone(), (b"second",))

    def test_singleton_and_payload_bounds(self):
        db = sqlite3.connect(":memory:")
        try:
            db.executescript(SCHEMA.read_text(encoding="utf-8"))
            for args in [(2,b"valid"), (1,b""), (1,b"x"*(16777216+1)), (1,"not bytes")]:
                with self.assertRaises(sqlite3.IntegrityError):
                    db.execute("INSERT INTO scheduler_lab_checkpoint VALUES(?,?)", args)
            self.assertEqual(db.execute("SELECT count(*) FROM scheduler_lab_checkpoint").fetchone(), (0,))
        finally:
            db.close()

if __name__ == "__main__":
    unittest.main()
