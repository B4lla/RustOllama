"""Independent execution of checked-in SQL, not the Rust/SQLx daemon."""
from pathlib import Path
import sqlite3
import unittest
ROOT = Path(__file__).resolve().parents[2] / 'crates/persistence'
def sql(name):
    return (ROOT / 'queries' / (name + '.sql')).read_text()
def migration(n):
    return next((ROOT / 'migrations').glob(f'{n:04d}_*.sql')).read_text()

class ReplayGrants(unittest.TestCase):
    def setUp(self):
        self.db = sqlite3.connect(':memory:')
        self.addCleanup(self.db.close)
        self.db.execute('PRAGMA foreign_keys=ON')
        self.db.executescript('BEGIN;\n' + '\n'.join(migration(i) for i in range(1,4)) + '\nPRAGMA user_version=3;\nCOMMIT;')
        self.db.execute(sql('bind_local_owner'), (42,'alice'))
        for owner, states in [('alice',['queued','preparing']), ('bob',['queued','failed'])]:
            self.db.execute('INSERT INTO run VALUES(?,?,?,?,?,?,?)',(owner,'run','corr',100,102,2,states[-1]))
            for i,state in enumerate(states,1):
                self.db.execute('INSERT INTO run_event VALUES(?,?,?,?,?,?,?,?)',(owner,'run',i,100+i,1,0,'local',state))
        self.db.execute(sql('ack_event'),('alice','run','old',1))
        self.db.commit()
    def migrate(self):
        self.db.executescript('BEGIN;\n'+migration(4)+'\nPRAGMA user_version=4;\nCOMMIT;')
    def grant(self, uid=42, run='run', client='ui'):
        return self.db.execute(sql('grant_replay'), (client,uid,run)).rowcount
    def read(self, uid=42, run='run', client='ui'):
        return self.db.execute(sql('replay_next'),(uid,run,client)).fetchone()
    def test_migrate_preserves_cursor_and_does_not_authorize(self):
        self.migrate()
        self.assertEqual(self.db.execute('PRAGMA user_version').fetchone(),(4,))
        self.assertEqual(self.db.execute('SELECT last_seq FROM event_cursor').fetchone(),(1,))
        self.assertIsNone(self.read(client='old'))
        self.assertEqual(self.grant(client='old'),1)
        self.assertEqual(self.read(client='old'),(1,2,2,102,'preparing',1,0))
        self.assertEqual(self.db.execute('PRAGMA foreign_key_check').fetchall(),[])
    def test_failed_migration_rolls_back(self):
        with self.assertRaises(sqlite3.OperationalError):
            self.db.executescript('BEGIN;\n'+migration(4)+'\nSELECT * FROM absent;\nPRAGMA user_version=4;\nCOMMIT;')
        self.db.rollback()
        self.assertEqual(self.db.execute('PRAGMA user_version').fetchone(),(3,))
        self.assertIsNone(self.db.execute("SELECT name FROM sqlite_master WHERE name='replay_grant'").fetchone())
    def test_denial_and_same_run_other_owner(self):
        self.migrate()
        self.assertIsNone(self.read())
        self.assertEqual(self.grant(uid=43),0)
        self.assertEqual(self.grant(run='missing'),0)
        self.assertEqual(self.grant(),1)
        self.assertEqual(self.grant(),0)
        self.assertIsNone(self.read(uid=43))
        self.assertIsNone(self.read(client='other'))
        self.assertEqual(self.read(),(0,2,1,101,'queued',1,0))
        self.db.execute(sql('ack_event'),('alice','run','ui',1))
        self.assertEqual(self.read(),(1,2,2,102,'preparing',1,0))
    def test_read_does_not_ack_and_end_is_distinct(self):
        self.migrate(); self.grant()
        self.assertEqual(self.read(),self.read())
        self.assertEqual(self.db.execute("SELECT count(*) FROM event_cursor WHERE client_id='ui'").fetchone(),(0,))
        self.assertEqual(self.db.execute(sql('replay_ack_binding'),(42,'run','ui')).fetchone(),('alice',0))
        self.assertEqual(self.db.execute(sql('ack_event'),('alice','run','ui',2)).rowcount,0)
        for seq in [1,2]: self.db.execute(sql('ack_event'),('alice','run','ui',seq))
        self.assertEqual(self.read(),(2,2,None,None,None,None,None))
    def test_revocation_keeps_cursor_and_tombstone(self):
        self.migrate(); self.grant()
        self.db.execute(sql('ack_event'),('alice','run','ui',1))
        self.assertEqual(self.db.execute(sql('revoke_replay'),('run','ui',43)).rowcount,0)
        self.assertEqual(self.db.execute(sql('revoke_replay'),('run','ui',42)).rowcount,1)
        self.assertEqual(self.grant(),0)
        self.assertIsNone(self.read())
        self.assertIsNone(self.db.execute(sql('replay_ack_binding'),(42,'run','ui')).fetchone())
        self.assertEqual(self.db.execute("SELECT last_seq FROM event_cursor WHERE client_id='ui'").fetchone(),(1,))
    def test_snapshot_revocation_policy(self):
        self.migrate(); self.grant(); self.db.commit()
        copy = sqlite3.connect(':memory:'); self.addCleanup(copy.close)
        self.db.backup(copy)
        copy.execute('UPDATE replay_grant SET revoked=1 WHERE revoked=0')
        self.assertIsNone(copy.execute(sql('replay_next'),(42,'run','ui')).fetchone())
        self.assertIsNotNone(self.read())
    def test_invalid_label_and_no_implicit_run(self):
        self.migrate()
        for bad in ['', 'bad id', 'x'*129]:
            with self.assertRaises(sqlite3.IntegrityError): self.grant(client=bad)
        self.assertEqual(self.grant(run='unknown'),0)

if __name__ == '__main__': unittest.main(verbosity=2)
