"""Independent SQLite execution of production SQL. Does not execute Rust/SQLx."""
from pathlib import Path
import sqlite3
import tempfile
import unittest
ROOT = Path(__file__).resolve().parents[2] / 'crates/persistence'
def sql(name):
    return (ROOT / 'queries' / (name + '.sql')).read_text()
def migration(n):
    return next((ROOT / 'migrations').glob(f'{n:04d}_*.sql')).read_text()
class History(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory(); self.addCleanup(temp.cleanup)
        self.path = Path(temp.name) / 'state.sqlite3'
        self.db = self.connect(); self.addCleanup(self.db.close)
        self.db.executescript('BEGIN;\n'+'\n'.join(migration(i) for i in range(1,6))+'\nPRAGMA user_version=5;\nCOMMIT;')
    def connect(self):
        db = sqlite3.connect(self.path)
        db.execute('PRAGMA foreign_keys=ON'); db.execute('PRAGMA journal_mode=WAL')
        return db
    def migrate(self):
        self.db.executescript('BEGIN;\n'+migration(6)+'\nPRAGMA user_version=6;\nCOMMIT;')
    def setup_history(self):
        self.migrate(); self.db.execute("INSERT INTO local_owner VALUES(1,42,'alice')")
        self.assertEqual(self.q('create_conversation',(42,'chat',100)).rowcount,1)
    def q(self,name,args=(),db=None):
        return (db or self.db).execute(sql(name),args)
    def append(self,mid='m1',text='hola',time=101,uid=42,chat='chat',role='user',db=None):
        return self.q('append_conversation_message',(uid,chat,mid,role,text,time),db).fetchone()
    def test_migration_preserves_existing_state(self):
        self.db.execute('UPDATE product_preference SET autostart_requested=1')
        self.q('queue_check_job',('job',100,100)); self.db.commit(); self.migrate()
        self.assertEqual(self.db.execute('PRAGMA user_version').fetchone(),(6,))
        self.assertEqual(self.db.execute('SELECT autostart_requested FROM product_preference').fetchone(),(1,))
        self.assertEqual(self.q('check_job_status',('job',)).fetchone()[0],'queued')
        self.assertEqual(self.q('history_integrity').fetchone(),(0,))
    def test_migration_rollback(self):
        with self.assertRaises(sqlite3.OperationalError):
            self.db.executescript('BEGIN;\n'+migration(6)+'\nSELECT * FROM absent;\nPRAGMA user_version=6;\nCOMMIT;')
        self.db.rollback()
        self.assertEqual(self.db.execute('PRAGMA user_version').fetchone(),(5,))
        self.assertIsNone(self.db.execute("SELECT 1 FROM sqlite_master WHERE name='conversation'").fetchone())
    def test_unbound_and_wrong_uid(self):
        self.migrate(); self.assertEqual(self.q('create_conversation',(42,'chat',100)).rowcount,0)
        self.db.execute("INSERT INTO local_owner VALUES(1,42,'alice')")
        self.q('create_conversation',(42,'chat',100)); self.append()
        self.assertEqual(self.q('create_conversation',(43,'chat2',100)).rowcount,0)
        self.assertIsNone(self.append(uid=43,mid='other'))
        self.assertEqual(self.q('list_conversations',(43,'',16)).fetchall(),[])
        self.assertEqual(self.q('read_conversation_messages',(43,'chat',0,16)).fetchall(),[])
        self.assertEqual(self.q('delete_conversation',(43,'chat',200)).rowcount,0)
    def test_owner_scope_even_with_same_chat_id(self):
        self.setup_history(); self.append()
        self.db.execute("INSERT INTO conversation VALUES('bob','chat',100,NULL)")
        self.db.execute("INSERT INTO conversation_message VALUES('bob','chat',1,'m1','user','bob only',101)")
        self.assertEqual(self.q('read_conversation_messages',(42,'chat',0,16)).fetchall(),[(1,'m1','user','hola',101)])
        self.q('delete_conversation',(42,'chat',200))
        self.assertEqual(self.db.execute("SELECT body FROM conversation_message WHERE owner_id='bob'").fetchall(),[('bob only',)])
    def test_sequence_duplicate_clock_regression_and_reopen(self):
        self.setup_history(); self.assertEqual(self.append(),(1,)); self.assertIsNone(self.append(text='different'))
        self.db.commit(); second=self.connect(); self.addCleanup(second.close)
        self.assertEqual(self.append('m2','adiós',90,db=second),(2,)); second.commit()
        self.assertEqual(self.q('read_conversation_messages',(42,'chat',1,1)).fetchall(),[(2,'m2','user','adiós',101)])
        self.assertEqual(self.q('read_conversation_messages',(42,'chat',2,1)).fetchall(),[])
        self.assertEqual(self.q('history_integrity').fetchone(),(0,))
    def test_byte_caps_and_roles(self):
        self.setup_history(); self.assertEqual(self.append(text='é'*32768),(1,))
        for body,role in [('é'*32769,'user'),('','user'),('hi','system')]:
            with self.assertRaises(sqlite3.IntegrityError): self.append('m2',body,role=role)
        self.assertEqual(self.append('m2','ok'),(2,))
    def test_tombstone_atomic_and_no_reuse(self):
        self.setup_history(); self.append(); self.db.commit()
        self.assertEqual(self.q('delete_conversation',(42,'chat',90)).rowcount,1)
        self.assertEqual(self.db.execute('SELECT deleted_ms FROM conversation').fetchone(),(101,))
        self.assertEqual(self.db.execute('SELECT count(*) FROM conversation_message').fetchone(),(0,))
        self.db.rollback(); self.assertEqual(self.db.execute('SELECT count(*) FROM conversation_message').fetchone(),(1,))
        self.q('delete_conversation',(42,'chat',200)); self.db.commit()
        self.assertEqual(self.q('create_conversation',(42,'chat',300)).rowcount,0)
        self.assertIsNone(self.append(mid='m2'))
        self.assertEqual(self.q('list_conversations',(42,'',16)).fetchall(),[])
        self.assertEqual(self.q('read_conversation_messages',(42,'chat',0,16)).fetchall(),[])
        with self.assertRaises(sqlite3.IntegrityError): self.db.execute('UPDATE conversation SET deleted_ms=NULL')
        with self.assertRaises(sqlite3.IntegrityError): self.db.execute('DELETE FROM conversation')
    def test_snapshot_guard_includes_deleted(self):
        self.migrate(); self.assertEqual(self.q('history_snapshot_blocked').fetchone(),(0,))
        self.db.execute("INSERT INTO local_owner VALUES(1,42,'alice')")
        self.q('create_conversation',(42,'chat',100)); self.assertEqual(self.q('history_snapshot_blocked').fetchone(),(1,))
        self.q('delete_conversation',(42,'chat',100)); self.assertEqual(self.q('history_snapshot_blocked').fetchone(),(1,))
    def test_integrity_detects_missing_sequence(self):
        self.setup_history(); self.append(); self.append('m2'); self.db.execute('DELETE FROM conversation_message WHERE seq=1')
        self.assertEqual(self.q('history_integrity').fetchone(),(1,))
    def test_chat_keyset_pages(self):
        self.setup_history()
        for id in ('aa','zz'): self.q('create_conversation',(42,id,100))
        self.assertEqual(self.q('list_conversations',(42,'',2)).fetchall(),[('aa',100),('chat',100)])
        self.assertEqual(self.q('list_conversations',(42,'chat',2)).fetchall(),[('zz',100)])
if __name__ == '__main__': unittest.main(verbosity=2)
