"""Independent SQLite execution of production migration/query files; not Rust/SQLx."""
from pathlib import Path
import sqlite3
import subprocess
import sys
import tempfile
import unittest
ROOT = Path(__file__).resolve().parents[2] / 'crates/persistence'
def sql(name):
    return (ROOT / 'queries' / (name + '.sql')).read_text()
def migration(n):
    return next((ROOT / 'migrations').glob(f'{n:04d}_*.sql')).read_text()

class MaintenanceJobs(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(); self.addCleanup(self.temp.cleanup)
        self.path = Path(self.temp.name) / 'state.sqlite3'
        self.db = self.connect(); self.addCleanup(self.db.close)
        self.db.executescript('BEGIN;\n'+'\n'.join(migration(i) for i in range(1,5))+'\nPRAGMA user_version=4;\nCOMMIT;')
    def connect(self):
        db = sqlite3.connect(self.path)
        db.execute('PRAGMA foreign_keys=ON')
        db.execute('PRAGMA journal_mode=WAL')
        return db
    def migrate(self, db=None):
        (db or self.db).executescript('BEGIN;\n'+migration(5)+'\nPRAGMA user_version=5;\nCOMMIT;')
    def q(self, name, args=(), db=None):
        return (db or self.db).execute(sql(name),args)
    def queue(self, job='a', t=100):
        return self.q('queue_check_job',(job,t,t)).rowcount
    def claim(self, job='a', t=110):
        return self.q('claim_check_job',(t,job)).rowcount
    def status(self, job='a', db=None):
        return self.q('check_job_status',(job,),db).fetchone()
    def test_inventory_keyset_and_all_states_without_mutation(self):
        self.migrate()
        for job in ['z', 'c', 'b', 'a', 'd', 'e']:
            self.queue(job)
        self.claim('a'); self.q('finish_check_job', ('passed', 120, 'a', 110))
        self.claim('b'); self.q('finish_check_job', ('failed', 120, 'b', 110))
        self.q('cancel_check_job', (120, 'c'))
        self.claim('d'); self.q('recover_check_jobs', (120,))
        self.claim('e')
        before = self.db.execute('SELECT * FROM maintenance_job ORDER BY job_id').fetchall()
        self.assertEqual(self.q('summarize_check_jobs').fetchall(), [(state, 1) for state in ['cancelled','failed','passed','queued','running','unknown']])
        cursor = ''; observed = []
        while True:
            rows = self.q('list_check_jobs', (cursor, 3)).fetchall()
            observed += [row[0] for row in rows[:2]]
            if len(rows) <= 2: break
            cursor = rows[1][0]
        self.assertEqual(observed, ['a','b','c','d','e','z'])
        self.assertEqual(self.q('list_check_jobs', ('zz', 3)).fetchall(), [])
        self.assertEqual(self.db.execute('SELECT * FROM maintenance_job ORDER BY job_id').fetchall(), before)
    def test_inventory_empty_and_exact_page_boundary(self):
        self.migrate()
        self.assertEqual(self.q('summarize_check_jobs').fetchall(), [])
        self.assertEqual(self.q('list_check_jobs', ('', 17)).fetchall(), [])
        for i in range(16): self.queue(f'job-{i:02}')
        self.assertEqual(len(self.q('list_check_jobs', ('', 17)).fetchall()), 16)
        self.queue('job-16')
        self.assertEqual(len(self.q('list_check_jobs', ('', 17)).fetchall()), 17)
        self.assertEqual([r[0] for r in self.q('list_check_jobs', ('job-15', 17)).fetchall()], ['job-16'])
    def test_next_job_is_stable_and_excludes_terminal_ids(self):
        self.migrate()
        for job, time in [('b', 200), ('a', 200), ('old', 100), ('cancelled', 50)]:
            self.queue(job, time)
        self.q('cancel_check_job', (300, 'cancelled'))
        self.assertEqual(self.q('next_check_job').fetchone(), ('old',))
        self.claim('old', 300)
        self.assertIsNone(self.q('next_check_job').fetchone())
        self.q('finish_check_job', ('passed', 310, 'old', 300))
        self.assertEqual(self.q('next_check_job').fetchone(), ('a',))
        self.claim('a', 320)
        self.q('finish_check_job', ('failed', 330, 'a', 320))
        self.assertEqual(self.q('next_check_job').fetchone(), ('b',))
        self.claim('b', 340)
        self.q('recover_check_jobs', (350,))
        self.assertIsNone(self.q('next_check_job').fetchone())

    def test_reopened_queue_selects_only_unclaimed_jobs_after_crash(self):
        self.migrate(); self.queue('a'); self.queue('b'); self.db.commit()
        program = "import sqlite3,sys,os; db=sqlite3.connect(sys.argv[1]); db.execute(sys.argv[2],(110,'a')); db.commit(); os._exit(17)"
        child = subprocess.run([sys.executable,'-c',program,str(self.path),sql('claim_check_job')],timeout=10)
        self.assertEqual(child.returncode,17)
        reopened = self.connect(); self.addCleanup(reopened.close)
        self.assertIsNone(self.q('next_check_job', db=reopened).fetchone())
        self.assertEqual(self.q('recover_check_jobs',(120,),reopened).rowcount,1)
        reopened.commit()
        self.assertEqual(self.q('next_check_job', db=reopened).fetchone(), ('b',))
        self.assertEqual(self.status('a', db=reopened)[0], 'unknown')
        self.assertEqual(self.q('claim_check_job',(130,'a'),reopened).rowcount,0)

    def test_migration_from_v4_preserves_grants_and_preferences(self):
        self.db.execute("UPDATE product_preference SET autostart_requested=1")
        self.db.execute("INSERT INTO local_owner VALUES(1,42,'alice')")
        self.db.execute("INSERT INTO run VALUES('alice','r','corr',100,100,1,'queued')")
        self.db.execute("INSERT INTO run_event VALUES('alice','r',1,100,1,0,'local','queued')")
        self.db.execute(sql('grant_replay'),('ui',42,'r')); self.db.commit()
        self.migrate()
        self.assertEqual(self.db.execute('PRAGMA user_version').fetchone(),(5,))
        self.assertEqual(self.db.execute('SELECT autostart_requested FROM product_preference').fetchone(),(1,))
        self.assertEqual(self.db.execute('SELECT revoked FROM replay_grant').fetchone(),(0,))
        self.assertEqual(self.db.execute('PRAGMA foreign_key_check').fetchall(),[])
        self.assertIsNone(self.status())
    def test_failed_migration_rolls_back(self):
        with self.assertRaises(sqlite3.OperationalError):
            self.db.executescript('BEGIN;\n'+migration(5)+'\nSELECT * FROM absent;\nPRAGMA user_version=5;\nCOMMIT;')
        self.db.rollback()
        self.assertEqual(self.db.execute('PRAGMA user_version').fetchone(),(4,))
        self.assertIsNone(self.db.execute("SELECT 1 FROM sqlite_master WHERE name='maintenance_job'").fetchone())
    def test_queue_claim_finish_once(self):
        self.migrate(); self.assertEqual(self.queue(),1); self.assertEqual(self.queue(),0)
        self.assertEqual(self.status(),('queued',100,100,None))
        self.assertEqual(self.claim(),1); self.assertEqual(self.claim(),0)
        self.assertEqual(self.status(),('running',100,110,110))
        self.assertEqual(self.q('finish_check_job',('passed',120,'a',109)).rowcount,0)
        self.assertEqual(self.q('finish_check_job',('passed',120,'a',110)).rowcount,1)
        self.assertEqual(self.status(),('passed',100,120,110))
        self.assertEqual(self.q('finish_check_job',('failed',130,'a',110)).rowcount,0)
        self.assertEqual(self.claim(),0); self.assertEqual(self.queue(),0)
    def test_only_one_active_across_connections(self):
        self.migrate(); self.queue(); self.queue('b'); self.db.commit()
        second=self.connect(); self.addCleanup(second.close)
        self.assertEqual(self.claim(),1); self.db.commit()
        self.assertEqual(self.q('claim_check_job',(120,'b'),second).rowcount,0)
        second.rollback()
        with self.assertRaises(sqlite3.IntegrityError):
            second.execute("UPDATE maintenance_job SET state='running',started_ms=120,updated_ms=120 WHERE job_id='b'")
        second.rollback()
        self.assertEqual(self.q('finish_check_job',('failed',130,'a',110)).rowcount,1); self.db.commit()
        self.assertEqual(self.q('claim_check_job',(140,'b'),second).rowcount,1)
    def test_cancellation_and_clock_regression(self):
        self.migrate(); self.queue(); self.queue('b')
        self.assertEqual(self.q('cancel_check_job',(90,'a')).rowcount,1)
        self.assertEqual(self.status(),('cancelled',100,100,None))
        self.assertEqual(self.claim(),0)
        self.assertEqual(self.claim('b',90),1)
        self.assertEqual(self.q('cancel_check_job',(120,'b')).rowcount,0)
        self.assertEqual(self.q('finish_check_job',('failed',95,'b',100)).rowcount,1)
        self.assertEqual(self.status('b'),('failed',100,100,100))
    def test_crash_reopen_and_recovery_no_retry(self):
        self.migrate(); self.queue(); self.queue('b'); self.claim(); self.db.commit()
        second=self.connect(); self.addCleanup(second.close)
        self.assertEqual(self.status(db=second),('running',100,110,110))
        self.assertEqual(self.q('recover_check_jobs',(120,),second).rowcount,1); second.commit()
        self.assertEqual(self.status(),('unknown',100,120,110))
        self.assertEqual(self.status('b'),('queued',100,100,None))
        self.assertEqual(self.q('recover_check_jobs',(130,)).rowcount,0)
        self.assertEqual(self.claim(),0)
        self.assertEqual(self.q('finish_check_job',('passed',140,'a',110)).rowcount,0)
    def test_process_exit_after_durable_claim(self):
        self.migrate(); self.queue(); self.db.commit()
        program = "import sqlite3,sys,os; db=sqlite3.connect(sys.argv[1]); db.execute(sys.argv[2],(110,'a')); db.commit(); os._exit(17)"
        child = subprocess.run([sys.executable,'-c',program,str(self.path),sql('claim_check_job')],timeout=10)
        self.assertEqual(child.returncode,17)
        self.assertEqual(self.status(),('running',100,110,110))
        self.assertEqual(self.q('recover_check_jobs',(120,)).rowcount,1)
        self.assertEqual(self.claim(),0)
        self.assertEqual(self.status(),('unknown',100,120,110))
    def test_restore_cancels_queued_and_marks_running_unknown(self):
        self.migrate(); self.queue(); self.queue('b'); self.queue('c')
        self.claim('c'); self.q('finish_check_job',('passed',120,'c',110)); self.claim(); self.db.commit()
        copy=sqlite3.connect(':memory:'); self.addCleanup(copy.close)
        self.db.backup(copy); self.q('restore_check_jobs',db=copy)
        self.assertEqual(self.status(db=copy),('unknown',100,110,110))
        self.assertEqual(self.status('b',copy),('cancelled',100,100,None))
        self.assertEqual(self.status('c',copy),('passed',100,120,110))
        self.assertEqual(self.status(),('running',100,110,110))
        self.assertEqual(self.q('claim_check_job',(130,'b'),copy).rowcount,0)
    def test_invalid_kind_state_and_identifier(self):
        self.migrate()
        for bad in ['', 'bad id', 'x'*129]:
            with self.assertRaises(sqlite3.IntegrityError): self.queue(bad)
        with self.assertRaises(sqlite3.IntegrityError):
            self.db.execute("INSERT INTO maintenance_job VALUES('bad','shell','queued',100,100,NULL)")
        self.queue()
        with self.assertRaises(sqlite3.IntegrityError):
            self.db.execute("UPDATE maintenance_job SET state='passed' WHERE job_id='a'")
        self.assertEqual(self.claim('absent'),0)

if __name__ == '__main__': unittest.main(verbosity=2)
