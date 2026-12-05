"""Independent execution of the actual SQLite migration and owner queries, not Rust."""
from pathlib import Path
import sqlite3
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2] / 'crates/persistence'
V1 = (ROOT / 'migrations/0001_initial.sql').read_text()
V2 = (ROOT / 'migrations/0002_product_policy.sql').read_text()
V3 = (ROOT / 'migrations/0003_local_owner.sql').read_text()
BIND = (ROOT / 'queries/bind_local_owner.sql').read_text()
SUMMARY = (ROOT / 'queries/local_owner_summary.sql').read_text()


class LocalOwner(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.path = Path(self.tmp.name) / 'state.sqlite3'
        self.db = sqlite3.connect(self.path)
        self.addCleanup(lambda: self.db.close())
        self.db.execute('PRAGMA foreign_keys=ON')
        self.db.executescript('BEGIN;\n' + V1 + '\n' + V2 + '\nPRAGMA user_version=2;\nCOMMIT;')
        self.db.execute('UPDATE product_preference SET autostart_requested=1')
        for owner, state in [('alice', 'interrupted'), ('bob', 'queued')]:
            states = ['queued', 'preparing', 'interrupted'] if owner == 'alice' else ['queued']
            self.db.execute('INSERT INTO run VALUES(?,?,?,?,?,?,?)', (owner, 'shared-run', 'corr', 100, 100 + len(states), len(states), state))
            for seq, event_state in enumerate(states, 1):
                self.db.execute('INSERT INTO run_event VALUES(?,?,?,?,?,?,?,?)', (owner, 'shared-run', seq, 100 + seq, 1, 0, 'local', event_state))
        self.db.execute("INSERT INTO event_cursor VALUES('bob','shared-run','client',1)")
        self.db.commit()

    def migrate(self):
        self.db.executescript('BEGIN;\n' + V3 + '\nPRAGMA user_version=3;\nCOMMIT;')

    def test_v2_upgrade_preserves_rows_and_has_no_binding(self):
        self.migrate()
        self.assertEqual(self.db.execute('PRAGMA user_version').fetchone(), (3,))
        self.assertEqual(self.db.execute('SELECT autostart_requested FROM product_preference').fetchone(), (1,))
        self.assertEqual(self.db.execute('SELECT count(*) FROM run_event').fetchone(), (4,))
        self.assertEqual(self.db.execute('SELECT last_seq FROM event_cursor').fetchone(), (1,))
        self.assertIsNone(self.db.execute(SUMMARY, (42,)).fetchone())
        self.assertEqual(self.db.execute('PRAGMA foreign_key_check').fetchall(), [])

    def test_rollback_of_failed_upgrade(self):
        with self.assertRaises(sqlite3.OperationalError):
            self.db.executescript('BEGIN;\n' + V3 + '\nSELECT * FROM missing;\nPRAGMA user_version=3;\nCOMMIT;')
        self.db.rollback()
        self.assertEqual(self.db.execute('PRAGMA user_version').fetchone(), (2,))
        self.assertIsNone(self.db.execute("SELECT name FROM sqlite_master WHERE name='local_owner'").fetchone())

    def test_binding_preserved_and_wrong_principal_cannot_read(self):
        self.migrate()
        self.assertEqual(self.db.execute(BIND, (42, 'alice')).rowcount, 1)
        for binding in [(42, 'alice'), (43, 'alice'), (42, 'bob')]:
            self.assertEqual(self.db.execute(BIND, binding).rowcount, 0)
        self.db.commit()
        self.db.close()
        self.db = sqlite3.connect(self.path)
        self.assertEqual(self.db.execute('SELECT linux_uid,owner_id FROM local_owner').fetchone(), (42, 'alice'))
        self.assertEqual(self.db.execute(SUMMARY, (42,)).fetchone(), (1, 1))
        self.assertIsNone(self.db.execute(SUMMARY, (43,)).fetchone())

    def test_empty_owner_and_invalid_values(self):
        self.migrate()
        for value in [(-1, 'alice'), (4294967296, 'alice'), (42, ''), (42, 'bad id')]:
            with self.assertRaises(sqlite3.IntegrityError):
                self.db.execute(BIND, value)
        self.db.execute(BIND, (4294967295, 'empty-owner'))
        self.assertEqual(self.db.execute(SUMMARY, (4294967295,)).fetchone(), (0, 0))
        self.assertIsNone(self.db.execute(SUMMARY, (42,)).fetchone())

    def test_snapshot_retains_binding_without_rebinding(self):
        self.migrate()
        self.db.execute(BIND, (42, 'alice'))
        self.db.commit()
        target = sqlite3.connect(':memory:')
        self.addCleanup(target.close)
        self.db.backup(target)
        self.assertEqual(target.execute(SUMMARY, (42,)).fetchone(), (1, 1))
        self.assertIsNone(target.execute(SUMMARY, (43,)).fetchone())
        self.assertEqual(target.execute(BIND, (43, 'alice')).rowcount, 0)

    def test_upgrade_v1_chain(self):
        other = sqlite3.connect(':memory:')
        self.addCleanup(other.close)
        other.executescript('BEGIN;\n' + V1 + '\nPRAGMA user_version=1;\nCOMMIT;')
        other.executescript('BEGIN;\n' + V2 + '\n' + V3 + '\nPRAGMA user_version=3;\nCOMMIT;')
        self.assertEqual(other.execute('PRAGMA user_version').fetchone(), (3,))
        self.assertEqual(other.execute('SELECT * FROM product_preference').fetchone(), (1, 0))
        self.assertIsNone(other.execute(SUMMARY, (42,)).fetchone())


if __name__ == '__main__':
    unittest.main(verbosity=2)
