"""Tests for the integrated SQL metadata chain; no Rust or product dispatch."""
import sqlite3
import unittest
from f01_history import migration, sql


class CrossPhaseMigrations(unittest.TestCase):
    def setUp(self):
        self.db = sqlite3.connect(':memory:')
        self.addCleanup(self.db.close)
        self.db.execute('PRAGMA foreign_keys=ON')
        self.db.executescript('BEGIN;\n' + '\n'.join(migration(i) for i in range(1, 18)) + '\nPRAGMA user_version=17;\nCOMMIT;')
        self.db.execute("INSERT INTO local_owner VALUES(1,42,'alice')")
        self.db.execute("INSERT INTO owner_workspace(owner_id,workspace_id) VALUES('alice','ws')")
        self.hash = bytes(range(32))
        self.db.execute("INSERT INTO cas_blob VALUES(?,10,100)", (self.hash,))

    def ref(self, object_id, kind=0, scope='global', namespace='artifact'):
        self.db.execute("INSERT INTO cas_ref(owner_id,scope_kind,scope_id,namespace,object_id,blob_hash,created_ms) VALUES('alice',?,?,?,?,?,100)",
                        (kind, scope, namespace, object_id, self.hash))

    def reject(self, statement, params=()):
        with self.assertRaises(sqlite3.IntegrityError):
            self.db.execute(statement, params)

    def verify(self):
        self.assertEqual(self.db.execute('PRAGMA integrity_check(1)').fetchone(), ('ok',))
        self.assertIsNone(self.db.execute('PRAGMA foreign_key_check').fetchone())
        for name in ('cas_metadata_integrity','revision_metadata_integrity','scheduler_metadata_integrity','question_metadata_integrity'):
            self.assertEqual(self.db.execute(sql(name)).fetchone(), (0,), name)

    def test_cas_scope_lease_tombstone_and_no_physical_gc(self):
        self.ref('obj')
        self.reject("INSERT INTO cas_ref(owner_id,scope_kind,scope_id,namespace,object_id,blob_hash,created_ms) VALUES('bob',0,'global','artifact','obj',?,100)", (self.hash,))
        self.reject("INSERT INTO cas_ref(owner_id,scope_kind,scope_id,namespace,object_id,blob_hash,created_ms) VALUES('alice',1,'missing','artifact','obj',?,100)", (self.hash,))
        self.db.execute("INSERT INTO cas_lease VALUES('alice',0,'global','artifact','obj','lease',110,120,NULL)")
        tombstone = "UPDATE cas_ref SET deleted_ms=130,blob_hash=NULL WHERE object_id='obj'"
        self.reject(tombstone)
        self.db.execute("UPDATE cas_lease SET released_ms=140 WHERE lease_id='lease'")
        self.reject(tombstone)
        self.db.execute("UPDATE cas_ref SET deleted_ms=140,blob_hash=NULL WHERE object_id='obj'")
        self.reject("UPDATE cas_ref SET deleted_ms=NULL,blob_hash=? WHERE object_id='obj'", (self.hash,))
        self.reject("DELETE FROM cas_blob")
        self.reject("INSERT OR REPLACE INTO cas_blob VALUES(?,1,150)", (self.hash,))
        self.verify()

    def test_model_tags_and_workspace_revisions_pin_manifest(self):
        self.ref('model', namespace='model')
        self.ref('manifest', 1, 'ws', 'revision')
        self.db.execute("INSERT INTO model_revision(owner_id,model_id,revision_no,created_ms,manifest_ref,manifest_hash) VALUES('alice','m',1,110,'model',?)", (self.hash,))
        self.reject("INSERT INTO model_revision(owner_id,model_id,revision_no,created_ms,manifest_ref,manifest_hash) VALUES('alice','m',3,110,'model',?)", (self.hash,))
        self.db.execute("INSERT INTO model_tag_revision VALUES('alice','latest',1,'m',1,120)")
        self.db.execute("INSERT INTO model_tag_revision VALUES('alice','latest',2,NULL,NULL,121)")
        self.reject("INSERT OR REPLACE INTO model_tag_revision VALUES('alice','latest',1,'m',1,120)")
        self.db.execute("INSERT INTO workspace_revision(owner_id,workspace_id,revision_id,epoch,seq,created_ms,manifest_ref,manifest_hash) VALUES('alice','ws','r1',1,1,110,'manifest',?)", (self.hash,))
        self.reject("INSERT INTO workspace_revision(owner_id,workspace_id,revision_id,epoch,seq,parent_id,created_ms,manifest_ref,manifest_hash) VALUES('alice','ws','r3',1,3,'r1',120,'manifest',?)", (self.hash,))
        self.db.execute("INSERT INTO workspace_revision(owner_id,workspace_id,revision_id,epoch,seq,parent_id,created_ms,manifest_ref,manifest_hash) VALUES('alice','ws','r2',1,2,'r1',120,'manifest',?)", (self.hash,))
        self.reject("UPDATE cas_ref SET deleted_ms=130,blob_hash=NULL WHERE object_id='manifest'")
        self.verify()

    def setup_schedule(self):
        self.ref('prompt')
        self.db.execute("INSERT INTO scheduled_job(owner_id,job_id,scope_kind,scope_id,created_ms) VALUES('alice','job',0,'global',100)")
        self.db.execute("""INSERT INTO scheduled_job_revision(owner_id,job_id,revision_no,scope_kind,scope_id,created_ms,schedule_kind,tzid,rrule,missed,policy_hash,prompt_ref,prompt_hash,target_kind,model_ref,time_budget_ms,token_budget,max_attempts)
            VALUES('alice','job',1,0,'global',100,'recurring','UTC','FREQ=DAILY','skip',?,'prompt',?,'local','model',1000,100,3)""", (self.hash,self.hash))
        self.db.execute("INSERT INTO scheduled_occurrence(owner_id,job_id,due_ms,revision_no,idempotency_key,created_ms,latest_start_ms,expires_ms) VALUES('alice','job',200,1,'once',100,220,300)")
        self.db.execute("INSERT INTO scheduled_occurrence(owner_id,job_id,due_ms,revision_no,idempotency_key,created_ms,latest_start_ms,expires_ms) VALUES('alice','job',210,1,'second',100,240,310)")

    def attempt(self, due, number, attempt_id, now):
        self.db.execute("INSERT INTO scheduled_attempt VALUES('alice','job',?,?,?,'worker','reserved',?,?,260,NULL)",
                        (due,number,attempt_id,now,now))

    def test_scheduler_durable_attempt_identity_and_unknown_blocks_replacement(self):
        self.setup_schedule()
        with self.assertRaises(sqlite3.IntegrityError):
            self.attempt(200,1,'a',200)
        self.db.execute("UPDATE scheduled_job SET paused=0")
        self.attempt(200,1,'a',200)
        with self.assertRaises(sqlite3.IntegrityError):
            self.attempt(210,1,'b',210)
        self.db.execute("UPDATE scheduled_attempt SET state='released_before_dispatch',updated_ms=201,released_ms=201 WHERE attempt_id='a'")
        self.attempt(200,2,'a2',202)
        self.reject("UPDATE scheduled_attempt SET state='running',updated_ms=203 WHERE attempt_id='a'")
        self.db.execute("UPDATE scheduled_attempt SET state='running',updated_ms=203 WHERE attempt_id='a2'")
        self.db.execute("UPDATE scheduled_job SET paused=1")
        self.db.execute("UPDATE scheduled_attempt SET updated_ms=204,lease_until_ms=270 WHERE attempt_id='a2'")
        self.db.execute("UPDATE scheduled_attempt SET state='unknown',updated_ms=270 WHERE attempt_id='a2'")
        self.db.execute("UPDATE scheduled_job SET paused=0")
        with self.assertRaises(sqlite3.IntegrityError):
            self.attempt(210,1,'b',215)
        self.reject("UPDATE scheduled_occurrence SET close_reason='cancelled',closed_ms=271 WHERE due_ms=200")
        self.db.execute("UPDATE scheduled_attempt SET state='failed',updated_ms=271,released_ms=271 WHERE attempt_id='a2'")
        with self.assertRaises(sqlite3.IntegrityError):
            self.attempt(200,3,'a3',219)
        self.db.execute("UPDATE scheduled_occurrence SET close_reason='expired',closed_ms=310 WHERE due_ms=210")
        self.assertEqual(self.db.execute("SELECT due_ms,state FROM scheduled_occurrence_status ORDER BY due_ms").fetchall(), [(200,'failed'),(210,'expired')])
        self.db.execute("UPDATE scheduled_job SET paused=1,deleted_ms=311")
        self.verify()

    def test_scheduler_duplicate_occurrence_and_early_expiry(self):
        self.setup_schedule()
        self.reject("INSERT OR REPLACE INTO scheduled_occurrence(owner_id,job_id,due_ms,revision_no,idempotency_key,created_ms,latest_start_ms,expires_ms) VALUES('alice','job',215,1,'once',100,220,300)")
        self.reject("UPDATE scheduled_occurrence SET closed_ms=299,close_reason='expired' WHERE due_ms=200")
        self.reject("UPDATE scheduled_job SET deleted_ms=300")
        self.verify()

    def test_question_partial_final_and_no_implicit_consent(self):
        self.db.execute("INSERT INTO conversation VALUES('alice','chat',100,NULL)")
        self.db.execute("INSERT INTO conversation_session VALUES('alice','session','chat',100,NULL)")
        self.db.execute("INSERT INTO run VALUES('alice','run','corr',100,100,1,'queued')")
        self.db.execute("INSERT INTO run_session VALUES('alice','run','session')")
        self.db.execute("INSERT INTO run_event VALUES('alice','run',1,100,1,0,'local','queued')")
        self.ref('spec',3,'session')
        self.ref('answer',3,'session')
        self.db.execute("INSERT INTO question_request(owner_id,question_id,run_id,session_id,spec_ref,spec_hash,created_ms,expires_ms,updated_ms) VALUES('alice','q','run','session','spec',?,100,200,100)", (self.hash,))
        self.db.execute("INSERT INTO question_blocker VALUES('alice','q','task')")
        self.reject("UPDATE question_request SET state='answered',updated_ms=110")
        statement = """INSERT INTO question_answer(owner_id,question_id,session_id,version,idempotency_key,answer_ref,answer_hash,answered_ms,complete)
                       VALUES('alice','q','session',?,?,'answer',?,?,?)"""
        self.db.execute(statement, (1,'partial',self.hash,110,0))
        self.assertEqual(self.db.execute("SELECT state FROM question_request").fetchone(), ('pending',))
        self.reject(statement, (2,'partial',self.hash,120,1))
        self.reject(statement, (2,'late',self.hash,200,1))
        self.db.execute(statement, (2,'final',self.hash,199,1))
        self.assertEqual(self.db.execute("SELECT state,updated_ms FROM question_request").fetchone(), ('answered',199))
        self.reject(statement, (3,'again',self.hash,199,1))
        self.reject("UPDATE question_answer SET complete=1 WHERE version=1")
        self.db.execute("UPDATE question_request SET state='resumed',updated_ms=201")
        self.reject("UPDATE question_request SET state='pending',updated_ms=202")
        self.assertEqual(self.db.execute("SELECT state FROM run").fetchone(), ('queued',))
        self.verify()


if __name__ == '__main__':
    unittest.main(verbosity=2)
