"""Independent execution of production SQLite migration and queries; not Rust/SQLx."""
from f01_history import migration, sql
import sqlite3
import tempfile
import unittest
from pathlib import Path


class Preferences(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory(); self.addCleanup(temp.cleanup)
        self.path = Path(temp.name) / 'state.sqlite3'
        self.db = self.connect(); self.addCleanup(self.db.close)
        self.db.executescript('BEGIN;\n'+'\n'.join(migration(i) for i in range(1,11))+'\nPRAGMA user_version=10;\nCOMMIT;')
        self.db.execute("INSERT INTO local_owner VALUES(1,42,'alice')")
        self.q('create_workspace',(42,'w')); self.q('create_project',(42,'p','w'))
        self.q('create_conversation',(42,'chat',100)); self.q('bind_conversation_project',(42,'chat','p'))
        self.q('create_session',(42,'s','chat',101)); self.db.commit()
    def connect(self):
        db = sqlite3.connect(self.path); db.execute('PRAGMA foreign_keys=ON'); return db
    def q(self,name,args=(),db=None): return (db or self.db).execute(sql(name),args)
    def set(self,k,id,value,key='theme',uid=42): return self.q('owner_preference_set',(uid,k,id,key,value)).rowcount
    def resolve(self,k,id,key='theme',uid=42,db=None): return self.q('owner_preference_resolve',(uid,k,id,key),db).fetchone()
    def clear(self,k,id,key='theme',uid=42):
        self.db.commit()
        with self.db:
            self.db.execute("BEGIN")
            if self.q('owner_preference_require',(uid,k,id)).fetchone() != (1,): raise ValueError('scope unavailable')
            return self.q('owner_preference_clear',(uid,k,id,key)).rowcount
    def test_precedence_and_source(self):
        self.assertEqual(self.resolve(3,'s'),(None,None,None))
        for k,id,v in [(0,'global','system'),(1,'w','light'),(2,'p','dark'),(3,'s','light')]:
            self.assertEqual(self.set(k,id,v),1)
            self.assertEqual(self.resolve(3,'s'),(v,k,id))
        for k,id,v,source,sourceid in [(3,'s','dark',2,'p'),(2,'p','light',1,'w'),(1,'w','system',0,'global')]:
            self.assertEqual(self.clear(k,id),1); self.assertEqual(self.resolve(3,'s'),(v,source,sourceid))
        self.assertEqual(self.clear(0,'global'),1); self.assertEqual(self.clear(0,'global'),0)
        self.assertEqual(self.resolve(3,'s'),(None,None,None))
    def test_unscoped_and_sibling(self):
        self.set(0,'global','system'); self.set(2,'p','dark'); self.set(3,'s','light')
        self.q('create_conversation',(42,'free',100)); self.q('create_session',(42,'free','free',101))
        self.q('create_project',(42,'other','w'))
        self.assertEqual(self.resolve(3,'free'),('system',0,'global'))
        self.assertEqual(self.resolve(2,'other'),('system',0,'global'))
    def test_owner_isolation_and_missing(self):
        self.set(0,'global','dark'); self.db.execute("INSERT INTO owner_workspace VALUES('bob','foreign',0)"); self.db.commit()
        for uid,k,id in [(43,0,'global'),(42,1,'foreign'),(42,3,'chat'),(42,0,'wrong')]:
            self.assertEqual(self.set(k,id,'dark',uid=uid),0); self.assertIsNone(self.resolve(k,id,uid=uid))
            with self.assertRaises(ValueError): self.clear(k,id,uid=uid)
        with self.assertRaises(sqlite3.IntegrityError): self.db.execute("INSERT INTO owner_preference VALUES('bob',1,'foreign','theme','dark')")
        self.assertEqual(self.resolve(0,'global'),('dark',0,'global'))
    def test_legacy_and_policy_separation(self):
        self.db.execute("INSERT INTO setting VALUES(0,'global','theme','light')")
        self.assertEqual(self.resolve(0,'global'),(None,None,None)); self.set(0,'global','dark')
        self.assertEqual(self.db.execute('SELECT value FROM setting').fetchone(),('light',))
        self.assertEqual(self.db.execute('SELECT autostart_requested FROM product_preference').fetchone(),(0,))
    def test_validation_and_independent_keys(self):
        self.set(0,'global','light'); self.set(0,'global','dark'); self.set(3,'s','es','language')
        self.assertEqual(self.resolve(3,'s','language'),('es',3,'s'))
        self.assertEqual(self.resolve(3,'s'),('dark',0,'global'))
        for key,value in [('secret','token'),('theme','blue'),('language','xx')]:
            with self.assertRaises(sqlite3.IntegrityError): self.set(0,'global',value,key)
        with self.assertRaises(sqlite3.IntegrityError): self.db.execute("UPDATE owner_preference SET scope_kind=1,scope_id='w' WHERE scope_kind=0")
    def test_closed_retired_and_integrity(self):
        for k,id in [(1,'w'),(2,'p'),(3,'s')]: self.set(k,id,'dark')
        self.q('close_session',(42,'s',102)); self.q('delete_conversation_v7',(42,'chat',103)); self.q('retire_project',(42,'p')); self.q('retire_workspace',(42,'w')); self.db.commit()
        for k,id in [(1,'w'),(2,'p'),(3,'s')]:
            self.assertIsNone(self.resolve(k,id)); self.assertEqual(self.set(k,id,'light'),0)
            with self.assertRaises(ValueError): self.clear(k,id)
        self.assertEqual(self.q('owner_preference_integrity').fetchone(),(0,))
        self.assertEqual(self.db.execute('SELECT count(*) FROM owner_preference').fetchone(),(3,))
    def test_persistence_snapshot_and_corruption(self):
        self.assertEqual(self.q('owner_preference_snapshot_blocked').fetchone(),(0,))
        self.set(0,'global','dark'); self.db.commit(); other=self.connect(); self.addCleanup(other.close)
        self.assertEqual(self.resolve(3,'s',db=other),('dark',0,'global'))
        self.assertEqual(self.q('owner_preference_snapshot_blocked',db=other).fetchone(),(1,))
        self.db.execute('DROP TRIGGER owner_preference_insert_guard'); self.db.execute("INSERT INTO owner_preference VALUES('alice',3,'absent','theme','dark')")
        self.assertEqual(self.q('owner_preference_integrity').fetchone(),(1,))
    def test_upgrade_all_origins(self):
        for origin in range(1,10):
            with self.subTest(origin=origin), sqlite3.connect(':memory:') as db:
                db.execute('PRAGMA foreign_keys=ON'); db.executescript('\n'.join(migration(i) for i in range(1,origin+1)))
                db.execute("INSERT INTO setting VALUES(0,'global','theme','dark')"); db.commit()
                db.executescript('BEGIN;\n'+'\n'.join(migration(i) for i in range(origin+1,11))+'\nPRAGMA user_version=10;\nCOMMIT;')
                self.assertEqual(db.execute('SELECT value FROM setting').fetchone(),('dark',))
                self.assertEqual(db.execute('SELECT count(*) FROM owner_preference').fetchone(),(0,))
                self.assertEqual(db.execute('PRAGMA foreign_key_check').fetchall(),[])
    def test_migration_rollback(self):
        with sqlite3.connect(':memory:') as db:
            db.executescript('\n'.join(migration(i) for i in range(1,10))+'\nPRAGMA user_version=9;')
            with self.assertRaises(sqlite3.OperationalError): db.executescript('BEGIN;\n'+migration(10)+'\nSELECT * FROM absent;\nCOMMIT;')
            db.rollback(); self.assertEqual(db.execute('PRAGMA user_version').fetchone(),(9,))
            self.assertIsNone(db.execute("SELECT 1 FROM sqlite_master WHERE name='owner_preference'").fetchone())

if __name__ == '__main__': unittest.main()
