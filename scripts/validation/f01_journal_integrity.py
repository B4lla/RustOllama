#!/usr/bin/env python3
"""Exercise the exact SQL used by F01, independently of SQLx and the daemon."""
from pathlib import Path
import sqlite3
import unittest

ROOT = Path(__file__).resolve().parents[2] / 'crates/persistence'
SCHEMA = (ROOT / 'migrations/0001_initial.sql').read_text()
CHECK = (ROOT / 'queries/journal_integrity.sql').read_text()
RECOVERY = (ROOT / 'queries/recovery_preflight.sql').read_text()


class JournalIntegrity(unittest.TestCase):
    def setUp(self):
        self.db = sqlite3.connect(':memory:')
        self.addCleanup(self.db.close)
        self.db.execute('PRAGMA foreign_keys=ON')
        self.db.executescript(SCHEMA)
        for owner in ('alice', 'bob'):
            self.db.execute('INSERT INTO run VALUES(?,?,?,?,?,?,?)', (owner, 'r', 'c', 100, 103, 3, 'model'))
            self.db.executemany('INSERT INTO run_event VALUES(?,?,?,?,?,?,?,?)', [
                (owner, 'r', 1, 101, 1, 0, 'local', 'queued'),
                (owner, 'r', 2, 102, 1, 0, 'local', 'preparing'),
                (owner, 'r', 3, 103, 1, 0, 'local', 'model'),
            ])
        self.db.commit()

    def flag(self, query=CHECK):
        return self.db.execute(query).fetchone()[0]

    def test_valid(self):
        self.assertEqual(self.flag(), 0)
        self.assertEqual(self.flag(RECOVERY), 0)

    def test_semantic_errors(self):
        for mutation in (
            "DELETE FROM run_event WHERE owner_id='alice' AND seq=2",
            "UPDATE run_event SET state='model' WHERE seq=1 AND owner_id='alice'",
            "UPDATE run_event SET state='queued' WHERE seq=2 AND owner_id='alice'",
            "UPDATE run_event SET state='cancelled' WHERE seq=2 AND owner_id='alice'",
            "UPDATE run_event SET timestamp_ms=99 WHERE seq=1 AND owner_id='alice'",
            "UPDATE run_event SET timestamp_ms=104 WHERE seq=2 AND owner_id='alice'",
            "UPDATE run_event SET state='interrupted',origin='remote_node' WHERE seq=2 AND owner_id='alice'",
            "UPDATE run SET last_ms=104 WHERE owner_id='alice'",
            "UPDATE run SET last_seq=2 WHERE owner_id='alice'",
            "UPDATE run_event SET seq=4 WHERE seq=2 AND owner_id='alice'",
            "DELETE FROM scope WHERE kind=0",
        ):
            with self.subTest(mutation=mutation):
                self.db.execute('SAVEPOINT mutation')
                self.db.execute(mutation)
                self.assertEqual(self.db.execute('PRAGMA integrity_check').fetchone()[0], 'ok')
                self.assertEqual(self.flag(), 1)
                self.db.execute('ROLLBACK TO mutation')
                self.db.execute('RELEASE mutation')
        self.assertEqual(self.flag(), 0)

    def test_stored_version(self):
        self.db.execute('PRAGMA ignore_check_constraints=ON')
        self.db.execute("UPDATE run_event SET version_minor=1 WHERE owner_id='bob' AND seq=3")
        self.assertEqual(self.flag(), 1)
        self.assertEqual(self.flag(RECOVERY), 1)

    def test_recovery_guards(self):
        for mutation in (
            "UPDATE run SET last_seq=9223372036854775807 WHERE owner_id='alice'",
            "UPDATE run SET last_seq=1 WHERE owner_id='alice'",
            "UPDATE run SET last_ms=104 WHERE owner_id='alice'",
            "DELETE FROM run_event WHERE owner_id='alice' AND seq=3",
            "INSERT INTO run_event VALUES('alice','r',4,104,1,0,'local','model')",
        ):
            with self.subTest(mutation=mutation):
                self.db.execute('SAVEPOINT mutation')
                self.db.execute(mutation)
                self.assertEqual(self.flag(RECOVERY), 1)
                self.db.execute('ROLLBACK TO mutation')
                self.db.execute('RELEASE mutation')

    def test_valid_terminal(self):
        self.db.execute("UPDATE run_event SET state='interrupted' WHERE seq=3 AND owner_id='alice'")
        self.db.execute("UPDATE run SET state='interrupted' WHERE owner_id='alice'")
        self.assertEqual(self.flag(), 0)
        self.assertEqual(self.flag(RECOVERY), 0)

    def test_recovery_does_not_claim_full_scan(self):
        self.db.execute("DELETE FROM run_event WHERE owner_id='bob' AND seq=2")
        self.assertEqual(self.flag(RECOVERY), 0)
        self.assertEqual(self.flag(), 1)


if __name__ == '__main__':
    unittest.main(verbosity=2)
