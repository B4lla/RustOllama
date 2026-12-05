"""Independent SQLite execution of production v8 SQL, not Rust/SQLx."""
from f01_history import migration, sql
import sqlite3
import tempfile
import unittest
from pathlib import Path


class Catalog(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.path = Path(tmp.name) / 'state.sqlite3'
        self.db = self.connect()
        self.db.executescript('BEGIN;\n' + '\n'.join(migration(i) for i in range(1, 8)) + '\nPRAGMA user_version=7;\nCOMMIT;')
        self.db.execute("INSERT INTO local_owner VALUES(1,42,'alice')")
        self.q('create_conversation', (42, 'chat', 100))
        self.db.commit()

    def connect(self):
        db = sqlite3.connect(self.path)
        self.addCleanup(db.close)
        db.execute('PRAGMA foreign_keys=ON')
        db.execute('PRAGMA journal_mode=WAL')
        return db

    def migrate(self):
        self.db.executescript('BEGIN;\n' + migration(8) + '\nPRAGMA user_version=8;\nCOMMIT;')

    def q(self, name, args=(), db=None):
        return (db or self.db).execute(sql(name), args)

    def setup_catalog(self):
        self.migrate()
        self.assertEqual(self.q('create_workspace', (42, 'w')).rowcount, 1)
        self.assertEqual(self.q('create_project', (42, 'p', 'w')).rowcount, 1)

    def test_migration_preserves_existing_session(self):
        self.q('create_session', (42, 'old', 'chat', 101)); self.db.commit()
        self.setup_catalog()
        self.assertEqual(self.db.execute('PRAGMA user_version').fetchone(), (8,))
        self.assertEqual(self.q('list_sessions', (42, '', 16)).fetchall(), [('old', 'chat', 101, None)])
        self.assertIsNone(self.q('session_project_ref', (42, 'old')).fetchone())
        self.assertEqual(self.q('bind_conversation_project', (42, 'chat', 'p')).rowcount, 0)

    def test_migration_rollback(self):
        with self.assertRaises(sqlite3.OperationalError):
            self.db.executescript('BEGIN;\n' + migration(8) + '\nSELECT * FROM absent;\nCOMMIT;')
        self.db.rollback()
        self.assertEqual(self.db.execute('PRAGMA user_version').fetchone(), (7,))
        self.assertIsNone(self.db.execute("SELECT 1 FROM sqlite_master WHERE name='owner_workspace'").fetchone())

    def test_all_upgrade_origins(self):
        for origin in range(1, 8):
            with self.subTest(origin=origin):
                db = sqlite3.connect(':memory:')
                try:
                    db.execute('PRAGMA foreign_keys=ON')
                    db.executescript('BEGIN;\n' + '\n'.join(migration(i) for i in range(1, origin+1)) + f'\nPRAGMA user_version={origin};\nCOMMIT;')
                    db.executescript('BEGIN;\n' + '\n'.join(migration(i) for i in range(origin+1, 9)) + '\nPRAGMA user_version=8;\nCOMMIT;')
                    self.assertEqual(db.execute(sql('catalog_integrity')).fetchone(), (0,))
                    self.assertEqual(db.execute('PRAGMA foreign_key_check').fetchall(), [])
                finally:
                    db.close()

    def test_binding_persists_and_inherits(self):
        self.setup_catalog()
        self.assertEqual(self.q('bind_conversation_project', (42, 'chat', 'p')).rowcount, 1)
        self.assertEqual(self.q('create_session', (42, 's', 'chat', 102)).rowcount, 1)
        self.db.commit(); other = self.connect()
        self.assertEqual(self.q('conversation_project_ref', (42, 'chat'), other).fetchone(), ('w', 'p'))
        self.assertEqual(self.q('session_project_ref', (42, 's'), other).fetchone(), ('w', 'p'))
        self.assertEqual(self.q('catalog_integrity', db=other).fetchone(), (0,))

    def test_wrong_owner_and_cross_owner(self):
        self.setup_catalog()
        self.db.execute("INSERT INTO owner_workspace VALUES('bob','other',0)")
        self.db.execute("INSERT INTO owner_project VALUES('bob','other-p','other',0)")
        self.assertEqual(self.q('create_workspace', (43, 'new')).rowcount, 0)
        self.assertEqual(self.q('create_project', (42, 'new', 'other')).rowcount, 0)
        self.assertEqual(self.q('bind_conversation_project', (42, 'chat', 'other-p')).rowcount, 0)
        self.assertEqual(self.q('bind_conversation_project', (43, 'chat', 'p')).rowcount, 0)
        self.assertEqual(self.q('list_workspaces', (43, '', 16)).fetchall(), [])
        self.assertEqual(self.q('list_projects', (42, 'other', '', 16)).fetchall(), [])
        self.assertEqual(self.q('retire_workspace', (43, 'w')).rowcount, 0)
        self.assertEqual(self.q('retire_project', (43, 'p')).rowcount, 0)
        self.q('bind_conversation_project', (42, 'chat', 'p')); self.q('create_session', (42, 's', 'chat', 101))
        self.assertIsNone(self.q('conversation_project_ref', (43, 'chat')).fetchone())
        self.assertIsNone(self.q('session_project_ref', (43, 's')).fetchone())
        self.db.execute("INSERT INTO owner_workspace VALUES('bob','w',0)")
        self.assertEqual(self.q('list_workspaces', (42, '', 16)).fetchall(), [('w', 0)])

    def test_retirement_dependency_chain(self):
        self.setup_catalog(); self.q('bind_conversation_project', (42, 'chat', 'p'))
        self.q('create_session', (42, 's', 'chat', 101))
        self.assertEqual(self.q('retire_workspace', (42, 'w')).rowcount, 0)
        self.assertEqual(self.q('retire_project', (42, 'p')).rowcount, 0)
        self.assertEqual(self.q('delete_conversation_v7', (42, 'chat', 200)).rowcount, 0)
        self.q('close_session', (42, 's', 200)); self.q('delete_conversation_v7', (42, 'chat', 200))
        self.assertEqual(self.q('retire_project', (42, 'p')).rowcount, 1)
        self.assertEqual(self.q('retire_workspace', (42, 'w')).rowcount, 1)
        self.assertEqual(self.q('session_project_ref', (42, 's')).fetchone(), ('w','p'))
        self.assertEqual(self.q('create_workspace', (42, 'w')).rowcount, 0)
        self.assertEqual(self.q('create_project', (42, 'new', 'w')).rowcount, 0)
        self.assertEqual(self.q('catalog_integrity').fetchone(), (0,))

    def test_immutable_and_no_reuse(self):
        self.setup_catalog(); self.q('create_project', (42, 'p2', 'w'))
        self.q('bind_conversation_project', (42, 'chat', 'p'))
        self.assertEqual(self.q('bind_conversation_project', (42, 'chat', 'p2')).rowcount, 0)
        for statement in ["INSERT OR REPLACE INTO conversation_project VALUES('alice','chat','p2')", "INSERT OR REPLACE INTO owner_project VALUES('alice','p','w',0)", "INSERT OR REPLACE INTO owner_workspace VALUES('alice','w',0)", "UPDATE conversation_project SET project_id='p2'", "DELETE FROM conversation_project", "DELETE FROM owner_workspace", "DELETE FROM owner_project", "UPDATE owner_project SET project_id='changed'", "UPDATE owner_workspace SET retired=1", "UPDATE owner_project SET retired=1 WHERE project_id='p'"]:
            with self.subTest(statement=statement), self.assertRaises(sqlite3.IntegrityError):
                self.db.execute(statement)

    def test_pagination_and_snapshot_block(self):
        self.migrate()
        self.assertEqual(self.q('catalog_snapshot_blocked').fetchone(), (0,))
        for w in ['a', 'b', 'c']:
            self.q('create_workspace', (42,w))
        for p in ['a', 'b', 'c']:
            self.q('create_project', (42,p,'a'))
        self.assertEqual(self.q('list_workspaces', (42,'a',1)).fetchall(), [('b',0)])
        self.assertEqual(self.q('list_projects', (42,'a','a',1)).fetchall(), [('b','a',0)])
        self.assertEqual(self.q('catalog_snapshot_blocked').fetchone(), (1,))

    def test_semantic_integrity_detects_corruption(self):
        self.setup_catalog(); self.q('bind_conversation_project', (42, 'chat', 'p'))
        self.db.execute('DROP TRIGGER project_retire_only')
        self.db.execute('UPDATE owner_project SET retired=1')
        self.assertEqual(self.q('catalog_integrity').fetchone(), (1,))


if __name__ == '__main__':
    unittest.main()
