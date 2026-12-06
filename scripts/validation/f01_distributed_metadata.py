"""Disposable SQL fixtures for v23–26. No node, runtime, network or real data."""
import sqlite3
import unittest
from f01_history import migration, sql


class DistributedMetadata(unittest.TestCase):
    def setUp(self):
        self.db = sqlite3.connect(':memory:')
        self.addCleanup(self.db.close)
        self.db.execute('PRAGMA foreign_keys=ON')
        self.db.executescript('BEGIN;\n' + '\n'.join(migration(i) for i in range(1,27)) + '\nPRAGMA user_version=26;\nCOMMIT;')
        self.db.execute("INSERT INTO local_owner VALUES(1,42,'alice')")
        self.db.execute("INSERT INTO owner_workspace(owner_id,workspace_id) VALUES('alice','ws')")
        self.db.execute("INSERT INTO owner_project(owner_id,project_id,workspace_id) VALUES('alice','project','ws')")
        self.h=bytes(range(32))
        self.db.execute("INSERT INTO cas_blob VALUES(?,10,100)",(self.h,))
        self.ref('manifest',1,'ws','revision')
        self.db.execute("""INSERT INTO workspace_revision(owner_id,workspace_id,revision_id,epoch,seq,created_ms,manifest_ref,manifest_hash)
                        VALUES('alice','ws','r1',1,1,100,'manifest',?)""",(self.h,))

    def ref(self,name,kind,scope,namespace='artifact'):
        self.db.execute("INSERT INTO cas_ref(owner_id,scope_kind,scope_id,namespace,object_id,blob_hash,created_ms) VALUES('alice',?,?,?,?,?,100)",(kind,scope,namespace,name,self.h))

    def reject(self,stmt,args=()):
        with self.assertRaises(sqlite3.IntegrityError):
            self.db.execute(stmt,args)

    def verify(self):
        self.assertEqual(self.db.execute('PRAGMA integrity_check(1)').fetchone(),('ok',))
        self.assertIsNone(self.db.execute('PRAGMA foreign_key_check').fetchone())
        for q in ('node_resource_integrity','delegation_memory_integrity','workspace_sync_integrity','test_job_integrity'):
            self.assertEqual(self.db.execute(sql(q)).fetchone(),(0,),q)

    def node(self,epoch=1,at=100):
        self.db.execute("INSERT INTO node_identity_epoch VALUES('alice','node',?,?,'review',?,1000,NULL)",(epoch,bytes([epoch])*32,at))
        self.db.execute("INSERT INTO node_inventory_revision VALUES('alice','node',?,1,'boot',?,?)",(epoch,self.h,at+1))
        self.db.execute("INSERT INTO node_memory_domain VALUES('alice','node',?,1,'ram','shared',1000,800,600,'measured')",(epoch,))
        self.db.execute("INSERT INTO node_device VALUES('alice','node',?,1,'gpu','ram','gpu',?)",(epoch,self.h))
        self.db.execute("INSERT INTO node_inventory_seal VALUES('alice','node',?,1,?)",(epoch,at+2))

    def lease(self,lease_id,work,kind='agent',size=100,epoch=1,at=110,expiry=200):
        self.db.execute("""INSERT INTO resource_lease(owner_id,lease_id,node_id,epoch,inventory_no,domain_id,work_ref,kind,bytes,acquired_ms,expires_ms)
                         VALUES('alice',?,'node',?,1,'ram',?,?,?,?,?)""",(lease_id,epoch,work,kind,size,at,expiry))

    def release(self,lease_id,at):
        self.db.execute("UPDATE resource_lease SET released_ms=?,release_evidence=? WHERE lease_id=?",(at,self.h,lease_id))

    def snapshot(self,snapshot_id,work,at=110):
        self.db.execute("""INSERT INTO workspace_snapshot_lease(owner_id,snapshot_id,workspace_id,revision_id,node_id,epoch,work_ref,policy_hash,bytes,acquired_ms,expires_ms)
                         VALUES('alice',?,'ws','r1','node',1,?,?,10,?,200)""",(snapshot_id,work,self.h,at))

    def transfer(self,snapshot_id,at=111):
        self.db.execute("INSERT INTO workspace_transfer_receipt VALUES('alice',?,?,?,10,'verified',?,?)",(snapshot_id,snapshot_id,self.h,self.h,at))

    def test_capacity_revocation_and_held_expired_lease(self):
        self.node()
        self.lease('l1','a',size=400)
        with self.assertRaises(sqlite3.IntegrityError):
            self.lease('l2','b',size=201,at=201,expiry=300)
        self.db.execute("UPDATE node_identity_epoch SET revoked_ms=210")
        self.node(2,211)
        with self.assertRaises(sqlite3.IntegrityError):
            self.lease('l2','b',epoch=2,at=220,expiry=300)
        self.release('l1',221)
        self.lease('l2','b',epoch=2,at=222,expiry=300)
        self.verify()

    def test_memory_consent_epoch_and_manual_decision_tombstone(self):
        self.ref('memory',2,'project')
        stmt="""INSERT INTO project_memory_revision(owner_id,project_id,memory_id,revision_no,consent_no,kind,content_ref,content_hash,evidence_ref,pinned,recorded_ms,deleted)
                VALUES('alice','project','memo',1,1,'decision','memory',?,'evidence',1,110,0)"""
        self.reject(stmt,(self.h,))
        self.db.execute("INSERT INTO memory_consent_revision VALUES('alice','project',1,1,'actor',105)")
        self.db.execute(stmt,(self.h,))
        self.assertEqual(self.db.execute("SELECT count(*) FROM project_memory_consent_current").fetchone(),(1,))
        self.db.execute("INSERT INTO memory_consent_revision VALUES('alice','project',2,0,'actor',120)")
        self.db.execute("INSERT INTO memory_consent_revision VALUES('alice','project',3,1,'actor',130)")
        self.assertEqual(self.db.execute("SELECT count(*) FROM project_memory_consent_current").fetchone(),(0,))
        self.db.execute("""INSERT INTO project_memory_revision(owner_id,project_id,memory_id,revision_no,consent_no,kind,evidence_ref,pinned,recorded_ms,deleted)
                        VALUES('alice','project','memo',2,3,'decision','evidence',0,131,1)""")
        self.reject(stmt,(self.h,))
        self.verify()

    def test_delegation_dependency_and_budget(self):
        self.node()
        self.db.execute("INSERT INTO conversation VALUES('alice','chat',100,NULL)")
        self.db.execute("INSERT INTO conversation_project VALUES('alice','chat','project')")
        self.db.execute("INSERT INTO conversation_session VALUES('alice','session','chat',100,NULL)")
        self.db.execute("INSERT INTO run VALUES('alice','run','corr',100,100,1,'queued')")
        self.db.execute("INSERT INTO run_session VALUES('alice','run','session')")
        self.db.execute("INSERT INTO run_event VALUES('alice','run',1,100,1,0,'local','queued')")
        self.db.execute("INSERT INTO delegation_budget VALUES('alice','run','session','ws','r1',2,1,200,100,250,?)",(self.h,))
        def task(name,ordinal,tokens):
            self.db.execute("""INSERT INTO delegated_task VALUES('alice','run',?,?,?,'agent',?,?,?,'read_only',?,100,250)""",(name,ordinal,name,self.h,self.h,self.h,tokens))
        task('a',1,100)
        with self.assertRaises(sqlite3.IntegrityError):
            task('b',2,101)
        task('b',2,100)
        self.reject("INSERT INTO delegated_dependency VALUES('alice','run','a','b')")
        self.db.execute("INSERT INTO delegated_dependency VALUES('alice','run','b','a')")
        for t in ('a','b'):
            self.db.execute("INSERT INTO delegated_task_seal VALUES('alice','run',?,105)",(t,))
        self.lease('lb','attemptb')
        self.reject("INSERT INTO delegated_attempt VALUES('alice','run','b','attemptb','lb',111)")
        self.lease('la','attempta')
        self.db.execute("INSERT INTO delegated_attempt VALUES('alice','run','a','attempta','la',111)")
        self.db.execute("INSERT INTO delegated_event VALUES('alice','run','a',1,'reserved',111,NULL)")
        self.db.execute("INSERT INTO delegated_event VALUES('alice','run','a',2,'running',112,NULL)")
        self.db.execute("INSERT INTO delegated_event VALUES('alice','run','a',3,'unknown',201,NULL)")
        self.reject("INSERT INTO delegated_event VALUES('alice','run','a',4,'failed',202,?)",(self.h,))
        self.release('la',202)
        self.db.execute("INSERT INTO delegated_event VALUES('alice','run','a',4,'failed',203,?)",(self.h,))
        self.reject("INSERT INTO delegated_attempt VALUES('alice','run','b','attemptb','lb',203)")
        self.verify()

    def test_verified_snapshot_and_patch_not_authorized_by_review(self):
        self.node()
        self.snapshot('snap','work')
        self.reject("INSERT INTO workspace_transfer_receipt VALUES('alice','snap','receipt',?,10,'verified',?,111)",(bytes(32),self.h))
        self.transfer('snap')
        self.ref('patch',1,'ws')
        self.db.execute("""INSERT INTO patch_bundle(owner_id,workspace_id,patch_id,snapshot_id,base_revision,patch_ref,patch_hash,precondition_hash,postcondition_hash,evidence_hash,created_ms)
                        VALUES('alice','ws','patch','snap','r1','patch',?,?,?,?,112)""",(self.h,)*4)
        self.db.execute("INSERT INTO patch_review VALUES('alice','ws','patch','review','actor','accepted',?,113)",(self.h,))
        self.reject("INSERT INTO patch_apply_intent VALUES('alice','ws','patch','missing','idem','r1',114)")
        self.reject("UPDATE node_identity_epoch SET revoked_ms=110")
        self.db.execute("UPDATE workspace_snapshot_lease SET released_ms=115,release_evidence=?",(self.h,))
        self.verify()

    def test_test_job_platform_and_release_before_completion(self):
        self.node()
        self.ref('profile',2,'project')
        self.ref('result',2,'project')
        self.db.execute("""INSERT INTO test_profile_revision(owner_id,project_id,profile_id,revision_no,profile_ref,profile_hash,policy_hash,review_ref,os,arch,timeout_ms,recorded_ms)
                        VALUES('alice','project','profile',1,'profile',?,?,'review','linux','x86_64',150,100)""",(self.h,self.h))
        self.db.execute("INSERT INTO test_job VALUES('alice','job','project','profile',1,'ws','r1','idem',100,250)")
        self.lease('lease','attempt','test')
        self.snapshot('snapshot','attempt')
        self.transfer('snapshot')
        attempt="INSERT INTO test_job_attempt VALUES('alice','job','attempt','lease','snapshot',?,?,'x86_64',112)"
        self.reject(attempt,(self.h,'windows'))
        self.db.execute(attempt,(self.h,'linux'))
        self.db.execute("INSERT INTO test_job_event VALUES('alice','job',1,'reserved',112,NULL)")
        self.db.execute("INSERT INTO test_job_event VALUES('alice','job',2,'running',113,NULL)")
        self.reject("INSERT INTO test_job_event VALUES('alice','job',3,'completed',114,?)",(self.h,))
        self.release('lease',115)
        self.db.execute("UPDATE workspace_snapshot_lease SET released_ms=115,release_evidence=?",(self.h,))
        self.db.execute("""INSERT INTO test_job_result(owner_id,job_id,project_id,result_ref,result_hash,exit_code,duration_ms,recorded_ms)
                        VALUES('alice','job','project','result',?,0,2,116)""",(self.h,))
        self.db.execute("INSERT INTO test_job_event VALUES('alice','job',3,'completed',117,?)",(self.h,))
        self.reject("INSERT INTO test_job_event VALUES('alice','job',4,'running',118,NULL)")
        self.verify()


if __name__ == '__main__':
    unittest.main(verbosity=2)
