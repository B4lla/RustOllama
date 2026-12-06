"""Independent tests of production restore SQL, not the Rust/SQLx adapter."""
import sqlite3
import unittest
from f01_history import migration, sql

LIMIT = 4096

def new_db():
    db = sqlite3.connect(':memory:')
    db.execute('PRAGMA foreign_keys=ON')
    db.executescript('\n'.join(migration(i) for i in range(1,11)) + '\nPRAGMA user_version=10;')
    db.execute("INSERT INTO local_owner VALUES(1,42,'alice')")
    db.commit()
    return db

def inventory(db):
    terminals = db.execute(sql('restore_terminal_inventory'), (LIMIT+1,)).fetchall()
    prefs = db.execute(sql('restore_preference_inventory'), (LIMIT+1,)).fetchall()
    if max(len(terminals), len(prefs)) > LIMIT:
        raise ValueError('incomplete inventory')
    return set(terminals), set(prefs), db.execute(sql('restore_pending_counts')).fetchone()

def differences(authority, candidate):
    a, ap, _ = inventory(authority)
    b, bp, pending = inventory(candidate)
    return len(a-b), len({row for row in b-a if row[0] != 'grant'}), len(bp-ap), pending

def run(db, name, state='queued'):
    db.execute("INSERT INTO run VALUES('alice',?,'corr',100,101,1,'queued')", (name,))
    db.execute("INSERT INTO run_event VALUES('alice',?,1,101,1,0,'local','queued')", (name,))
    if state != 'queued':
        db.execute("INSERT INTO run_event VALUES('alice',?,2,102,1,0,'local',?)", (name,state))
        db.execute("UPDATE run SET last_seq=2,last_ms=102,state=? WHERE run_id=?", (state,name))

def seed(db):
    db.execute(sql('create_workspace'), (42,'w'))
    db.execute(sql('create_project'), (42,'p','w'))
    db.execute(sql('create_conversation'), (42,'chat',100))
    db.execute(sql('bind_conversation_project'), (42,'chat','p'))
    db.execute(sql('create_session'), (42,'s','chat',101))
    db.execute(sql('append_conversation_message'), (42,'chat','m','user','secret fixture',102))
    db.execute("INSERT INTO owner_preference VALUES('alice',0,'global','theme','dark')")
    run(db,'r','completed')
    db.execute("INSERT INTO replay_grant VALUES('alice','r','ui',0)")
    db.commit()

def retire(db):
    db.execute("UPDATE conversation_session SET closed_ms=103 WHERE session_id='s'")
    db.execute(sql('delete_conversation_v7'), (42,'chat',104))
    db.execute(sql('retire_project'), (42,'p'))
    db.execute(sql('retire_workspace'), (42,'w'))
    db.execute(sql('revoke_replay'), ('r','ui',42))
    db.execute("DELETE FROM owner_preference")
    db.commit()

def quarantine(db):
    with db:
        a = db.execute(sql('restore_interrupt_events')).rowcount
        b = db.execute(sql('restore_interrupt_runs')).rowcount
        if a != b:
            raise ValueError('projection mismatch')
        db.execute('UPDATE product_preference SET autostart_requested=0 WHERE singleton=1')
        db.execute('UPDATE replay_grant SET revoked=1 WHERE revoked=0')
        db.execute(sql('restore_check_jobs'))

class RestoreAudit(unittest.TestCase):
    def setUp(self):
        self.a, self.b = new_db(), new_db()
        self.addCleanup(self.a.close); self.addCleanup(self.b.close)

    def test_inventory_covers_terminal_classes_and_no_bodies(self):
        seed(self.a); retire(self.a)
        rows, prefs, pending = inventory(self.a)
        self.assertEqual({r[0] for r in rows}, {'conversation','session','workspace','project','grant'})
        self.assertEqual(prefs, set()); self.assertEqual(pending, (0,0,0,0))
        self.assertNotIn('secret fixture', repr(rows))
        self.assertEqual(self.a.execute('SELECT count(*) FROM conversation_message').fetchone(), (0,))

    def test_stale_snapshot_and_absence(self):
        seed(self.a); retire(self.a)
        self.assertEqual(differences(self.a,self.b), (5,0,0,(0,0,0,0)))
        seed(self.b)
        self.assertEqual(differences(self.a,self.b), (5,0,1,(1,0,0,0)))
        self.assertEqual(self.b.execute('SELECT count(*) FROM conversation_message').fetchone(), (1,))
        retire(self.b)
        self.assertEqual(differences(self.a,self.b), (0,0,0,(0,0,0,0)))

    def test_terminal_timestamp_mismatch(self):
        seed(self.a); seed(self.b); retire(self.a)
        self.b.execute("UPDATE conversation_session SET closed_ms=105 WHERE session_id='s'")
        self.assertEqual(differences(self.a,self.b)[:2], (5,1))

    def test_extra_revocation_safe_extra_deletion_not(self):
        seed(self.a); seed(self.b)
        self.b.execute("UPDATE replay_grant SET revoked=1")
        self.assertEqual(differences(self.a,self.b), (0,0,0,(0,0,0,0)))
        self.b.execute("UPDATE conversation_session SET closed_ms=103")
        self.assertEqual(differences(self.a,self.b)[:2], (0,1))

    def test_changed_preference_is_not_current(self):
        seed(self.a); seed(self.b)
        self.a.execute("UPDATE owner_preference SET value='light'")
        self.assertEqual(differences(self.a,self.b)[2], 1)

    def test_limit_no_silent_truncation(self):
        self.a.executemany("INSERT INTO conversation VALUES('alice',?,100,101)", ((f'chat{i}',) for i in range(LIMIT+1)))
        with self.assertRaises(ValueError): inventory(self.a)

    def test_quarantine_transaction_and_idempotence(self):
        for name,state in [('queued','queued'),('active','preparing'),('finished','completed')]: run(self.a,name,state)
        self.a.execute("INSERT INTO replay_grant VALUES('alice','active','ui',0)")
        self.a.execute("INSERT INTO maintenance_job VALUES('j','integrity_check','queued',100,100,NULL)")
        self.a.execute("INSERT INTO maintenance_job VALUES('j2','integrity_check','running',100,102,101)")
        self.a.execute('UPDATE product_preference SET autostart_requested=1')
        self.a.commit(); self.a.backup(self.b)
        self.assertEqual(inventory(self.b)[2], (1,2,2,1))
        quarantine(self.b); quarantine(self.b)
        self.assertEqual(inventory(self.b)[2], (0,0,0,0))
        self.assertEqual(self.b.execute('SELECT run_id,state,last_seq,last_ms FROM run ORDER BY run_id').fetchall(), [('active','interrupted',3,102),('finished','completed',2,102),('queued','interrupted',2,101)])
        self.assertEqual(self.b.execute('SELECT job_id,state FROM maintenance_job ORDER BY job_id').fetchall(), [('j','cancelled'),('j2','unknown')])
        self.assertEqual(self.b.execute(sql('journal_integrity')).fetchone(), (0,))
        self.assertEqual(inventory(self.a)[2], (1,2,2,1))

    def test_projection_failure_rolls_back_events(self):
        run(self.a,'active','preparing'); self.a.commit()
        self.a.execute("CREATE TRIGGER stop_update BEFORE UPDATE ON run BEGIN SELECT RAISE(ABORT,'fixture failure'); END")
        with self.assertRaises(sqlite3.IntegrityError): quarantine(self.a)
        self.assertEqual(self.a.execute('SELECT count(*) FROM run_event').fetchone(), (2,))
        self.assertEqual(self.a.execute('SELECT state FROM run').fetchone(), ('preparing',))
        self.assertEqual(self.a.execute(sql('journal_integrity')).fetchone(), (0,))

if __name__ == '__main__': unittest.main()
