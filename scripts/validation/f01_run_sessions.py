"""SQLite production migration/query checks, not Rust/SQLx execution."""
from f01_history import migration, sql
import sqlite3
import tempfile
import unittest
from pathlib import Path


class RunSessions(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory(); self.addCleanup(temp.cleanup)
        self.path = Path(temp.name) / 'state.sqlite3'
        self.db = self.connect(); self.addCleanup(self.db.close)
        self.db.executescript('BEGIN;\n' + '\n'.join(migration(i) for i in range(1, 10)) + '\nPRAGMA user_version=9;\nCOMMIT;')
        self.db.execute("INSERT INTO local_owner VALUES(1,42,'alice')")
        self.q('create_conversation', (42, 'chat', 100))
        self.q('create_workspace', (42, 'w')); self.q('create_project', (42, 'p', 'w'))
        self.q('bind_conversation_project', (42, 'chat', 'p'))
        self.q('create_session', (42, 's', 'chat', 101)); self.db.commit()

    def connect(self):
        db = sqlite3.connect(self.path)
        db.execute('PRAGMA foreign_keys=ON'); db.execute('PRAGMA journal_mode=WAL')
        return db

    def q(self, name, args=(), db=None):
        return (db or self.db).execute(sql(name), args)

    def start(self, run='r', uid=42, owner='alice', session='s', time=102):
        # Fixture reproduces the transaction order of append_session_start.
        with self.db:
            self.db.execute('INSERT INTO run VALUES(?,?,?,?,?,1,\'queued\')', (owner, run, 'corr', time, time))
            if self.q('bind_new_run_session', (uid, owner, run, session)).rowcount != 1:
                raise ValueError('binding unavailable')
            self.db.execute("INSERT INTO run_event VALUES(?,?,1,?,1,0,'local','queued')", (owner, run, time))

    def advance(self, state, time, run='r'):
        seq = self.db.execute("SELECT last_seq+1 FROM run WHERE owner_id='alice' AND run_id=?", (run,)).fetchone()[0]
        with self.db:
            self.db.execute("UPDATE run SET state=?,last_ms=?,last_seq=? WHERE owner_id='alice' AND run_id=?", (state,time,seq,run))
            self.db.execute("INSERT INTO run_event VALUES('alice',?,?,?,1,0,'local',?)", (run,seq,time,state))

    def test_all_upgrade_origins_and_legacy(self):
        for origin in range(1, 9):
            with self.subTest(origin=origin), sqlite3.connect(':memory:') as db:
                db.execute('PRAGMA foreign_keys=ON')
                db.executescript('\n'.join(migration(i) for i in range(1, origin+1)))
                db.execute("INSERT INTO run VALUES('alice','old','corr',1,1,1,'queued')")
                db.execute("INSERT INTO run_event VALUES('alice','old',1,1,1,0,'local','queued')")
                db.commit()
                db.executescript('BEGIN;\n'+'\n'.join(migration(i) for i in range(origin+1, 10))+'\nPRAGMA user_version=9;\nCOMMIT;')
                self.assertEqual(db.execute('SELECT run_id FROM run').fetchall(), [('old',)])
                self.assertEqual(db.execute('SELECT count(*) FROM run_session').fetchone(), (0,))
                self.assertEqual(db.execute(sql('run_session_integrity')).fetchone(), (0,))
                self.assertEqual(db.execute('PRAGMA foreign_key_check').fetchall(), [])

    def test_atomic_failure_and_owner(self):
        for uid, owner, session, time in [(43,'alice','s',102),(42,'bob','s',102),(42,'alice','missing',102),(42,'alice','s',100)]:
            with self.assertRaises(ValueError): self.start(uid=uid,owner=owner,session=session,time=time)
            self.assertEqual(self.db.execute('SELECT count(*) FROM run').fetchone(), (0,))
            self.assertEqual(self.db.execute('SELECT count(*) FROM run_session').fetchone(), (0,))
        self.db.execute("INSERT INTO conversation VALUES('bob','other',100,NULL)")
        self.db.execute("INSERT INTO conversation_session VALUES('bob','foreign','other',101,NULL)"); self.db.commit()
        with self.assertRaises(ValueError): self.start(session='foreign')
        self.start(); self.assertIsNone(self.q('run_session_ref',(43,'r')).fetchone())

    def test_persistence_and_project_inheritance(self):
        self.start(); other = self.connect(); self.addCleanup(other.close)
        self.assertEqual(self.q('run_session_ref',(42,'r'),other).fetchone(), ('s','chat','w','p'))
        self.assertEqual(self.q('journal_integrity',db=other).fetchone(), (0,))
        self.assertEqual(self.q('run_session_integrity',db=other).fetchone(), (0,))
        self.assertEqual(self.q('history_snapshot_blocked',db=other).fetchone(), (1,))

    def test_closure_and_retirement(self):
        self.start(); self.start('r2')
        with self.assertRaises(sqlite3.IntegrityError): self.q('close_session',(42,'s',103))
        self.db.rollback(); self.advance('completed',110)
        with self.assertRaises(sqlite3.IntegrityError): self.q('close_session',(42,'s',111))
        self.db.rollback(); self.advance('cancelled',112,'r2')
        with self.assertRaises(sqlite3.IntegrityError): self.q('close_session',(42,'s',111))
        self.db.rollback(); self.assertEqual(self.q('close_session',(42,'s',112)).rowcount,1)
        self.q('delete_conversation_v7',(42,'chat',113)); self.q('retire_project',(42,'p')); self.q('retire_workspace',(42,'w')); self.db.commit()
        self.assertEqual(self.q('run_session_ref',(42,'r')).fetchone(), ('s','chat','w','p'))
        with self.assertRaises(ValueError): self.start('new',time=114)

    def test_no_late_binding_or_mutation(self):
        self.start()
        for statement in ["UPDATE run_session SET session_id='other'", "DELETE FROM run_session", "INSERT OR REPLACE INTO run_session VALUES('alice','r','s')"]:
            with self.assertRaises(sqlite3.IntegrityError): self.db.execute(statement)
            self.db.rollback()
        self.db.execute("INSERT INTO run VALUES('alice','old','corr',102,102,1,'queued')")
        self.db.execute("INSERT INTO run_event VALUES('alice','old',1,102,1,0,'local','queued')"); self.db.commit()
        with self.assertRaises(sqlite3.IntegrityError): self.q('bind_new_run_session',(42,'alice','old','s'))
        self.db.rollback(); self.assertIsNone(self.q('run_session_ref',(42,'old')).fetchone())

    def test_unscoped_session(self):
        self.q('create_conversation',(42,'other',100)); self.q('create_session',(42,'other-s','other',101)); self.db.commit()
        self.start(session='other-s')
        self.assertEqual(self.q('run_session_ref',(42,'r')).fetchone(), ('other-s','other',None,None))
        self.assertEqual(self.q('bind_conversation_project',(42,'other','p')).rowcount,0)

    def test_semantic_integrity_detects_corruption(self):
        self.start(); self.db.execute('DROP TRIGGER session_run_close_guard')
        self.q('close_session',(42,'s',110))
        self.assertEqual(self.q('run_session_integrity').fetchone(), (1,))

    def test_migration_rollback(self):
        with sqlite3.connect(':memory:') as db:
            db.executescript('\n'.join(migration(i) for i in range(1,9))+'\nPRAGMA user_version=8;')
            with self.assertRaises(sqlite3.OperationalError):
                db.executescript('BEGIN;\n'+migration(9)+'\nSELECT * FROM absent;\nCOMMIT;')
            db.rollback()
            self.assertEqual(db.execute('PRAGMA user_version').fetchone(),(8,))
            self.assertIsNone(db.execute("SELECT 1 FROM sqlite_master WHERE name='run_session'").fetchone())

if __name__ == '__main__': unittest.main()
