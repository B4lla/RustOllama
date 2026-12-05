"""Independent tests of actual SQL migration and cursor UPSERT, not Rust/SQLx."""
from pathlib import Path
import sqlite3
import tempfile
import unittest
ROOT = Path(__file__).resolve().parents[2] / 'crates/persistence'
V1 = (ROOT / 'migrations/0001_initial.sql').read_text()
V2 = (ROOT / 'migrations/0002_product_policy.sql').read_text()
ACK = (ROOT / 'queries/ack_event.sql').read_text()

class ProductPolicy(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.path = Path(self.temp.name) / 'state.sqlite3'
        self.db = sqlite3.connect(self.path)
        self.addCleanup(lambda: self.db.close())
        self.db.execute('PRAGMA foreign_keys=ON')
        self.db.executescript('BEGIN;\n' + V1 + '\nPRAGMA user_version=1;\nCOMMIT;')
        self.db.execute("INSERT INTO setting VALUES(0,'global','theme','dark')")
        self.db.execute("INSERT INTO run VALUES('owner','run','corr',100,102,2,'preparing')")
        self.db.executemany("INSERT INTO run_event VALUES('owner','run',?,?,1,0,'local',?)", [(1,101,'queued'),(2,102,'preparing')])
        self.db.commit()
    def migrate(self):
        self.db.executescript('BEGIN;\n' + V2 + '\nPRAGMA user_version=2;\nCOMMIT;')
    def test_additive_preserves_old_data(self):
        self.migrate()
        self.assertEqual(self.db.execute('PRAGMA user_version').fetchone(), (2,))
        self.assertEqual(self.db.execute('SELECT value FROM setting').fetchone(), ('dark',))
        self.assertEqual(self.db.execute('SELECT count(*) FROM run_event').fetchone(), (2,))
        self.assertEqual(self.db.execute('SELECT * FROM product_preference').fetchall(), [(1,0)])
        self.assertEqual(self.db.execute('PRAGMA foreign_key_check').fetchall(), [])
    def test_rollback_on_partial_migration(self):
        with self.assertRaises(sqlite3.OperationalError):
            self.db.executescript('BEGIN;\n' + V2 + '\nSELECT * FROM nonexistent;\nPRAGMA user_version=2;\nCOMMIT;')
        self.db.rollback()
        self.assertEqual(self.db.execute('PRAGMA user_version').fetchone(), (1,))
        self.assertIsNone(self.db.execute("SELECT name FROM sqlite_master WHERE name='product_preference'").fetchone())
    def test_autostart_persistent_and_constrained(self):
        self.migrate()
        self.db.execute('UPDATE product_preference SET autostart_requested=1 WHERE singleton=1')
        self.db.commit()
        self.db.close()
        self.db = sqlite3.connect(self.path)
        self.assertEqual(self.db.execute('SELECT autostart_requested FROM product_preference').fetchone(), (1,))
        for statement in ('INSERT INTO product_preference VALUES(2,0)', 'UPDATE product_preference SET autostart_requested=2'):
            with self.assertRaises(sqlite3.IntegrityError): self.db.execute(statement)
    def test_ack_cas_and_scope(self):
        self.migrate()
        self.assertEqual(self.db.execute(ACK, ('owner','run','client',1)).rowcount,1)
        self.assertEqual(self.db.execute(ACK, ('owner','run','client',1)).rowcount,0)
        self.assertEqual(self.db.execute(ACK, ('owner','run','client',2)).rowcount,1)
        self.assertEqual(self.db.execute(ACK, ('owner','run','client',1)).rowcount,0)
        self.db.execute(ACK, ('owner','run','other',1))
        self.assertEqual(self.db.execute('SELECT client_id,last_seq FROM event_cursor ORDER BY client_id').fetchall(), [('client',2),('other',1)])
        self.assertEqual(self.db.execute(ACK, ('owner','run','other',3)).rowcount,0)
        self.assertEqual(self.db.execute(ACK, ('owner','run','new',2)).rowcount,0)
        for args in [('other','run','client',1),('owner','run','bad id',1)]:
            with self.assertRaises(sqlite3.IntegrityError): self.db.execute(ACK,args)
    def test_snapshot_preserves_cursor(self):
        self.migrate()
        self.db.execute(ACK, ('owner','run','client',1)); self.db.commit()
        target = sqlite3.connect(':memory:')
        self.addCleanup(target.close)
        self.db.backup(target)
        self.assertEqual(target.execute('SELECT last_seq FROM event_cursor').fetchone(), (1,))
        self.assertEqual(target.execute('PRAGMA user_version').fetchone(), (2,))

if __name__ == '__main__': unittest.main()
