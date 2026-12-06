"""Independent SQL contract for v11, not Rust/SQLx. Written, not executed for 0.0.46."""
import sqlite3
import unittest
from f01_maintenance_jobs import migration, sql

class MaintenanceHistory(unittest.TestCase):
    def setUp(self):
        self.db = sqlite3.connect(':memory:')
        self.addCleanup(self.db.close)
        self.db.execute('PRAGMA foreign_keys=ON')
        self.db.executescript('\n'.join(migration(i) for i in range(1,11)))

    def migrate(self):
        self.db.executescript(migration(11))

    def queue(self, job='a'):
        return self.db.execute(sql('queue_check_job'), (job,100,100))

    def history(self, job='a'):
        return self.db.execute(sql('read_check_job_history'), (job,)).fetchall()

    def check(self):
        return self.db.execute(sql('maintenance_history_integrity')).fetchone()[0]

    def test_new_attempt_is_atomic_and_terminal(self):
        self.migrate()
        self.queue()
        self.assertEqual(self.queue().rowcount,0)
        self.db.execute(sql('claim_check_job'), (110,'a'))
        self.db.execute(sql('finish_check_job'), ('passed',120,'a',110))
        self.assertEqual(self.history(), [(1,'queued','queued',100,None), (2,'transition','running',110,110), (3,'transition','passed',120,110)])
        with self.assertRaises(sqlite3.IntegrityError):
            self.db.execute("UPDATE maintenance_job SET state='unknown' WHERE job_id='a'")
        with self.assertRaises(sqlite3.IntegrityError):
            self.db.execute("DELETE FROM maintenance_history WHERE job_id='a'")
        self.assertEqual(self.check(),0)

    def test_legacy_baseline_and_restore_quarantine(self):
        self.queue('a'); self.queue('b')
        self.db.execute(sql('claim_check_job'), (110,'a'))
        self.migrate()
        self.assertEqual(self.history(), [(1,'legacy_snapshot','running',110,110)])
        self.db.execute(sql('restore_check_jobs'))
        self.assertEqual(self.history(), [(1,'legacy_snapshot','running',110,110),(2,'transition','unknown',110,110)])
        self.assertEqual(self.history('b'), [(1,'legacy_snapshot','queued',100,None),(2,'transition','cancelled',100,None)])
        self.assertEqual(self.check(),0)

    def test_rollback_includes_trigger_writes(self):
        self.migrate(); self.queue(); self.db.commit()
        self.db.execute(sql('claim_check_job'), (110,'a'))
        self.db.rollback()
        self.assertEqual(self.history(), [(1,'queued','queued',100,None)])
        self.assertEqual(self.check(),0)

    def test_incomplete_ledger_detected_even_if_guard_bypassed(self):
        self.migrate(); self.queue()
        self.db.execute('DROP TRIGGER maintenance_history_delete_guard')
        self.db.execute("DELETE FROM maintenance_history WHERE job_id='a'")
        self.assertEqual(self.check(),1)

    def test_restore_inventory_is_bounded_and_contains_no_payload(self):
        self.migrate()
        for job in ['c','a','b']: self.queue(job)
        self.db.execute(sql('cancel_check_job'), (120,'a'))
        rows = self.db.execute(sql('restore_job_inventory'), (2,)).fetchall()
        self.assertEqual(rows, [('a','cancelled',100,120,None),('b','queued',100,100,None)])

if __name__ == '__main__': unittest.main()
