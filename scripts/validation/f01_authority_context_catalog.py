"""Disposable SQL fixtures for v18-22; no host, Rust, network or real data."""
import sqlite3
import unittest
from pathlib import Path
from f01_history import migration, sql


class Contracts(unittest.TestCase):
    def setUp(self):
        self.db = sqlite3.connect(':memory:')
        self.addCleanup(self.db.close)
        self.db.execute('PRAGMA foreign_keys=ON')
        self.db.executescript('BEGIN;\n' + '\n'.join(migration(i) for i in range(1,23)) + '\nPRAGMA user_version=22;\nCOMMIT;')
        self.db.execute("INSERT INTO local_owner VALUES(1,42,'alice')")
        self.db.execute("INSERT INTO owner_workspace(owner_id,workspace_id) VALUES('alice','ws')")
        self.db.execute("INSERT INTO conversation VALUES('alice','chat',100,NULL)")
        self.db.execute("INSERT INTO conversation_session VALUES('alice','session','chat',100,NULL)")
        self.add_run('run',100)
        self.h = bytes(range(32))
        self.db.execute("INSERT INTO cas_blob VALUES(?,10,100)",(self.h,))

    def add_run(self,name,at):
        self.db.execute("INSERT INTO run VALUES('alice',?,'corr',?,?,1,'queued')",(name,at,at))
        self.db.execute("INSERT INTO run_session VALUES('alice',?,'session')",(name,))
        self.db.execute("INSERT INTO run_event VALUES('alice',?,1,?,1,0,'local','queued')",(name,at))

    def ref(self,name,kind=3,scope='session',namespace='artifact'):
        self.db.execute("INSERT INTO cas_ref(owner_id,scope_kind,scope_id,namespace,object_id,blob_hash,created_ms) VALUES('alice',?,?,?,?,?,100)",(kind,scope,namespace,name,self.h))

    def reject(self,stmt,args=()):
        with self.assertRaises(sqlite3.IntegrityError):
            self.db.execute(stmt,args)

    def verify(self):
        self.assertEqual(self.db.execute('PRAGMA integrity_check(1)').fetchone(),('ok',))
        self.assertIsNone(self.db.execute('PRAGMA foreign_key_check').fetchone())
        for q in ('tool_authority_integrity','context_ledger_integrity','retrieval_metadata_integrity','extension_catalog_integrity','provider_metadata_integrity'):
            self.assertEqual(self.db.execute(sql(q)).fetchone(),(0,),q)

    def test_policy_seal_and_single_use_approval(self):
        self.db.execute("INSERT INTO tool_policy_revision VALUES('alice',0,'global',1,?,100)",(self.h,))
        self.db.execute("INSERT INTO tool_policy_rule VALUES('alice',0,'global',1,'r','write','ask',NULL)")
        self.db.execute("INSERT INTO tool_policy_seal VALUES('alice',0,'global',1,101)")
        self.reject("INSERT INTO tool_policy_rule VALUES('alice',0,'global',1,'r2','write','allow',NULL)")
        self.reject("INSERT OR REPLACE INTO tool_policy_rule VALUES('alice',0,'global',1,'r','write','allow',NULL)")
        self.db.execute("""INSERT INTO tool_call_intent(owner_id,call_id,run_id,session_id,idempotency_key,tool_id,action,schema_hash,args_hash,target_hash,effective_policy_hash,created_ms,deadline_ms)
                     VALUES('alice','call','run','session','idem','write','write',?,?,?,?,110,200)""",(self.h,)*4)
        dispatch="INSERT INTO tool_call_event VALUES('alice','call',1,'dispatch_intent',120,'approve',NULL)"
        self.reject(dispatch)
        self.db.execute("INSERT INTO tool_approval VALUES('alice','approve','call','actor','approved',111,150)")
        self.reject("INSERT INTO tool_call_event VALUES('alice','call',1,'dispatch_intent',150,'approve',NULL)")
        self.db.execute(dispatch)
        self.reject(dispatch)
        self.db.execute("INSERT INTO tool_call_event VALUES('alice','call',2,'unknown',160,NULL,NULL)")
        self.reject("INSERT INTO tool_call_event VALUES('alice','call',3,'dispatch_intent',161,'approve',NULL)")
        self.reject("INSERT INTO tool_call_event VALUES('alice','call',3,'succeeded',161,NULL,NULL)")
        self.db.execute("INSERT INTO tool_call_event VALUES('alice','call',3,'succeeded',161,NULL,?)",(self.h,))
        self.assertEqual(self.db.execute("SELECT state FROM tool_call_status").fetchone(),('succeeded',))
        self.verify()

    def context_revision(self,n,parent,at):
        self.db.execute("INSERT INTO context_revision VALUES('alice','session',?,?,?,?,?,?,1000,100,10,?)",
                        (n,parent,self.h,self.h,self.h,self.h,at))

    def item(self,name,category,critical=0):
        self.ref(name)
        self.db.execute("""INSERT INTO context_item(owner_id,session_id,item_id,origin_ref,category,content_ref,content_hash,bytes,created_ms,confidentiality,critical)
                        VALUES('alice','session',?,'origin',?,?,?,10,100,'local_only',?)""",(name,category,name,self.h,critical))

    def member(self,n,ordinal,name,pin=0):
        self.db.execute("INSERT INTO context_revision_item VALUES('alice','session',?,?,?,?,10,'estimated')",(n,ordinal,name,pin))

    def seal(self,n,tokens,at):
        self.db.execute("INSERT INTO context_receipt VALUES('alice','session',?,? ,?,'measured','evidence',?)",(n,self.h,tokens,at))

    def test_context_sealed_revision_compaction_and_undo(self):
        self.item('policy','policy',1)
        self.item('old','history')
        self.item('summary','summary')
        self.db.execute("INSERT INTO context_summary_source VALUES('alice','session','summary',1,'old')")
        self.context_revision(1,None,110)
        self.member(1,1,'policy',1)
        self.member(1,2,'old')
        self.seal(1,300,111)
        self.reject("INSERT INTO context_revision_item VALUES('alice','session',1,3,'summary',0,10,'estimated')")
        self.context_revision(2,1,112)
        self.member(2,1,'policy',1)
        self.member(2,2,'summary')
        self.seal(2,180,113)
        self.db.execute("INSERT INTO context_compaction VALUES('alice','session',2,1,'compact','compact','review',114)")
        self.context_revision(3,2,115)
        self.member(3,1,'policy',1)
        self.member(3,2,'old')
        self.seal(3,300,116)
        self.db.execute("INSERT INTO context_compaction VALUES('alice','session',3,2,'undo','undo','review',117)")
        self.reject("UPDATE context_item SET critical=0 WHERE item_id='policy'")
        self.verify()

    def test_retrieval_revocation_and_sealed_ranges(self):
        self.ref('txt',1,'ws','attachment')
        self.db.execute("""INSERT INTO attachment_record(owner_id,scope_kind,scope_id,attachment_id,object_ref,content_hash,bytes,media_kind,created_ms)
                        VALUES('alice',1,'ws','a','txt',?,10,'text',100)""",(self.h,))
        self.db.execute("""INSERT INTO retrieval_source_revision(owner_id,scope_kind,scope_id,source_id,revision_no,attachment_id,source_hash,workspace_revision_hash,bytes,created_ms)
                         VALUES('alice',1,'ws','source',1,'a',?,?,10,110)""",(self.h,self.h))
        self.reject("INSERT INTO retrieval_chunk VALUES('alice',1,'ws','source',1,1,0,11,1,1,?)",(self.h,))
        self.db.execute("INSERT INTO retrieval_chunk VALUES('alice',1,'ws','source',1,1,0,10,1,1,?)",(self.h,))
        self.reject("INSERT INTO retrieval_source_seal VALUES('alice',1,'ws','source',1,111,2)")
        self.db.execute("INSERT INTO retrieval_source_seal VALUES('alice',1,'ws','source',1,111,1)")
        self.assertEqual(self.db.execute("SELECT count(*) FROM retrieval_current_source").fetchone(),(1,))
        self.db.execute("UPDATE attachment_record SET revoked_ms=120")
        self.assertEqual(self.db.execute("SELECT count(*) FROM retrieval_current_source").fetchone(),(0,))
        self.reject("UPDATE attachment_record SET revoked_ms=NULL")
        self.verify()

    def test_connector_catalog_scope_epoch_and_ttl(self):
        self.ref('manifest',0,'global')
        self.db.execute("INSERT INTO extension_installation VALUES('alice',0,'global','inst','connector','origin',100,NULL)")
        self.db.execute("""INSERT INTO extension_revision(owner_id,installation_id,scope_kind,scope_id,revision_no,version_label,manifest_ref,manifest_hash,permissions_hash,review_ref,reviewed_ms)
                         VALUES('alice','inst',0,'global',1,'v1','manifest',?,?,'review',101)""",(self.h,self.h))
        self.db.execute("INSERT INTO extension_activation VALUES('alice','inst',1,1,102)")
        self.db.execute("INSERT INTO connector_account VALUES('alice','inst','acc',1,'test','vaultref',103,NULL)")
        self.db.execute("INSERT INTO connector_catalog_revision VALUES('alice','inst','acc',1,1,1,?,104,200)",(self.h,))
        self.db.execute("INSERT INTO connector_tool VALUES('alice','inst','acc',1,1,'tool',?,'read')",(self.h,))
        self.db.execute("INSERT INTO connector_catalog_seal VALUES('alice','inst','acc',1,1,105)")
        self.reject("INSERT INTO connector_tool VALUES('alice','inst','acc',1,1,'other',?,'write')",(self.h,))
        choice="INSERT INTO tool_exposure_revision VALUES('alice',0,'global','inst','acc',1,1,'tool',?,'on_demand',?)"
        self.reject(choice,(1,200))
        self.db.execute(choice,(1,106))
        self.db.execute("UPDATE connector_account SET revoked_ms=110")
        self.reject(choice,(2,111))
        self.db.execute("INSERT INTO connector_account VALUES('alice','inst','acc',2,'test','newref',111,NULL)")
        self.verify()

    def test_provider_epoch_usage_unknown_and_paid_api_block(self):
        self.db.execute("INSERT INTO provider_account_epoch VALUES('alice','codex',1,'codex','subscription','vaultref',100,NULL)")
        self.db.execute("INSERT INTO provider_capability_revision VALUES('alice','codex',1,1,'adapter',?,101,200)",(self.h,))
        self.db.execute("INSERT INTO provider_account_epoch VALUES('alice','paid',1,'other','api','vaultref',100,NULL)")
        self.db.execute("INSERT INTO provider_capability_revision VALUES('alice','paid',1,1,'adapter',?,101,200)",(self.h,))
        self.reject("INSERT INTO provider_session_binding VALUES('alice','session','paid',1,'thread',1,102)")
        self.db.execute("INSERT INTO provider_session_binding VALUES('alice','session','codex',1,'thread',1,102)")
        self.db.execute("INSERT INTO provider_turn_binding VALUES('alice','run','session','turn',103)")
        self.db.execute("INSERT INTO provider_usage_receipt VALUES('alice','run',1,'input_tokens',NULL,'unknown','receipt',104)")
        self.reject("INSERT INTO provider_usage_receipt VALUES('alice','run',2,'input_tokens',0,'unknown','receipt',105)")
        self.db.execute("UPDATE provider_account_epoch SET revoked_ms=110 WHERE account_id='codex'")
        self.add_run('run2',111)
        self.reject("INSERT INTO provider_turn_binding VALUES('alice','run2','session','turn2',112)")
        self.verify()

    def test_disposable_fts(self):
        cache=sqlite3.connect(':memory:')
        try:
            path=Path(__file__).resolve().parents[2]/'crates/persistence/labs/f09/ephemeral_fts.sql'
            cache.executescript(path.read_text())
            cache.execute("INSERT INTO retrieval_fts VALUES('s',1,1,'synthetic hello world')")
            self.assertEqual(cache.execute("SELECT source_id,ordinal FROM retrieval_fts WHERE retrieval_fts MATCH ?",('hello',)).fetchall(),[('s',1)])
            self.assertEqual(self.db.execute("SELECT count(*) FROM sqlite_schema WHERE name='retrieval_fts'").fetchone(),(0,))
        finally:
            cache.close()


if __name__ == '__main__':
    unittest.main(verbosity=2)
