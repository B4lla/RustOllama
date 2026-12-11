"""Independent contract for v12 SQL; authored, NOT executed for 0.0.51."""
import sqlite3
import unittest
from f01_maintenance_jobs import migration, sql

class MaintenanceWindows(unittest.TestCase):
    def setUp(self):
        self.db = sqlite3.connect(':memory:')
        self.addCleanup(self.db.close)
        self.db.execute('PRAGMA foreign_keys=ON')
        self.db.executescript('\n'.join(migration(i) for i in range(1, 13)))

    def schedule(self, job='a', start=200, end=300):
        self.db.execute(sql('queue_check_job'), (job, 100, 100))
        self.db.execute('INSERT INTO maintenance_window VALUES(?,?,?)', (job, start, end))

    def test_selection_and_claim_boundaries(self):
        self.schedule()
        for at, eligible in [(199, False), (200, True), (299, True), (300, False)]:
            self.assertEqual(self.db.execute(sql('next_due_check_job'), (at,)).fetchone(), ('a',) if eligible else None)
        for at in [199, 300]:
            self.assertEqual(self.db.execute(sql('claim_due_check_job'), (at, 'a')).rowcount, 0)
        self.assertEqual(self.db.execute(sql('claim_due_check_job'), (200, 'a')).rowcount, 1)
        self.assertEqual(self.db.execute(sql('maintenance_window_integrity')).fetchone(), (0,))

    def test_expired_cancellation_is_durable_and_bounded(self):
        for n in range(129): self.schedule(f'job{n:03}')
        self.assertEqual(self.db.execute(sql('expire_check_windows'), (299,)).rowcount, 0)
        self.assertEqual(self.db.execute(sql('expire_check_windows'), (300,)).rowcount, 128)
        self.assertEqual(self.db.execute(sql('expire_check_windows'), (300,)).rowcount, 1)
        self.assertEqual(self.db.execute(sql('expire_check_windows'), (300,)).rowcount, 0)
        self.assertIsNone(self.db.execute(sql('next_due_check_job'), (250,)).fetchone())
        self.assertEqual(self.db.execute(sql('maintenance_history_integrity')).fetchone(), (0,))

    def test_raw_claim_and_window_mutation_are_guarded(self):
        self.schedule()
        for statement in ["UPDATE maintenance_job SET state='running',started_ms=300,updated_ms=300 WHERE job_id='a'",
                          "UPDATE maintenance_window SET expires_ms=500 WHERE job_id='a'",
                          "DELETE FROM maintenance_window WHERE job_id='a'"]:
            with self.assertRaises(sqlite3.IntegrityError): self.db.execute(statement)

    def test_queue_snapshot_partitions_and_running_blocks_dispatch(self):
        self.schedule('scheduled')
        self.db.execute(sql('queue_check_job'), ('manual', 100, 100))
        self.schedule('terminal')
        self.db.execute(sql('cancel_check_job'), (150, 'terminal'))
        for at, expected in [(199, (2, 0, 1, 0, 1, 0, 200, 'manual')),
                             (200, (2, 0, 1, 1, 0, 0, None, 'manual')),
                             (299, (2, 0, 1, 1, 0, 0, None, 'manual')),
                             (300, (2, 0, 1, 0, 0, 1, None, 'manual'))]:
            self.assertEqual(self.db.execute(sql('check_queue_snapshot'), (at,)).fetchone(), expected)
        self.assertEqual(self.db.execute(sql('claim_due_check_job'), (200, 'manual')).rowcount, 1)
        self.assertEqual(self.db.execute(sql('check_queue_snapshot'), (200,)).fetchone(),
                         (1, 1, 0, 1, 0, 0, None, None))
        self.assertIsNone(self.db.execute(sql('next_due_check_job'), (200,)).fetchone())

    def test_candidate_order_and_pending_inventory(self):
        self.assertEqual(self.db.execute(sql('check_queue_snapshot'), (100,)).fetchone(),
                         (0, 0, 0, 0, 0, 0, None, None))
        self.schedule('scheduled')
        for job in ['b', 'a', 'c']:
            self.db.execute(sql('queue_check_job'), (job, 150, 150))
        self.db.execute(sql('cancel_check_job'), (160, 'c'))
        for at, candidate in [(199, 'a'), (200, 'scheduled'), (300, 'a')]:
            self.assertEqual(self.db.execute(sql('check_queue_snapshot'), (at,)).fetchone()[-1], candidate)
            self.assertEqual(self.db.execute(sql('next_due_check_job'), (at,)).fetchone(), (candidate,))
        self.assertEqual([r[0] for r in self.db.execute(sql('list_pending_check_jobs'), ('', 2))], ['a', 'b'])
        self.assertEqual([r[0] for r in self.db.execute(sql('list_pending_check_jobs'), ('b', 2))], ['scheduled'])
        self.assertEqual(self.db.execute(sql('claim_due_check_job'), (200, 'scheduled')).rowcount, 1)
        self.assertIsNone(self.db.execute(sql('check_queue_snapshot'), (200,)).fetchone()[-1])
        self.assertEqual(self.db.execute(sql('recover_check_jobs'), (201,)).rowcount, 1)
        self.assertEqual(self.db.execute(sql('check_queue_snapshot'), (201,)).fetchone()[-1], 'a')
        self.assertEqual(self.db.execute(sql('maintenance_history_integrity')).fetchone(), (0,))

    def test_joined_inventory_includes_terminal_windows_and_stable_pages(self):
        self.db.execute(sql('queue_check_job'), ('a', 100, 100))
        self.schedule('b')
        self.schedule('c')
        self.db.execute(sql('cancel_check_job'), (150, 'c'))
        def page(after, limit, mode):
            return self.db.execute(sql('list_check_details'), (after, limit, mode)).fetchall()
        self.assertEqual([r[0] for r in page('', 2, 'all')], ['a', 'b'])
        self.assertEqual([r[0] for r in page('b', 2, 'all')], ['c'])
        self.assertEqual([r[0] for r in page('', 16, 'pending')], ['a', 'b'])
        self.assertEqual([r[0] for r in page('', 16, 'scheduled')], ['b', 'c'])
        self.assertEqual(page('', 16, 'unsupported'), [])
        self.assertEqual(self.db.execute(sql('check_job_detail'), ('a',)).fetchone()[-2:], (None, None))
        self.assertEqual(self.db.execute(sql('check_job_detail'), ('c',)).fetchone()[-2:], (200, 300))
        self.assertIsNone(self.db.execute(sql('check_job_detail'), ('missing',)).fetchone())
        self.assertEqual(self.db.execute(sql('check_queue_snapshot'), (150,)).fetchone()[0], 2)

if __name__ == '__main__': unittest.main()
