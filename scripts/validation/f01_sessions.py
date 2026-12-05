"""Independent execution of v7 production SQL, not Rust or SQLx."""
from f01_history import migration, sql
import sqlite3
import tempfile
import unittest
from pathlib import Path


class Sessions(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.path = Path(temp.name) / 'state.sqlite3'
        self.db = self.connect()
        self.db.executescript('BEGIN;\n' + '\n'.join(migration(i) for i in range(1, 7)) + '\nPRAGMA user_version=6;\nCOMMIT;')
        self.db.execute("INSERT INTO local_owner VALUES(1,42,'alice')")
        self.q('create_conversation', (42, 'chat', 100))
        self.q('append_conversation_message', (42, 'chat', 'm1', 'user', 'fixture', 110))
        self.db.commit()

    def connect(self):
        db = sqlite3.connect(self.path)
        self.addCleanup(db.close)
        db.execute('PRAGMA foreign_keys=ON')
        db.execute('PRAGMA journal_mode=WAL')
        return db

    def migrate(self):
        self.db.executescript('BEGIN;\n' + migration(7) + '\nPRAGMA user_version=7;\nCOMMIT;')

    def q(self, name, args=(), db=None):
        return (db or self.db).execute(sql(name), args)

    def create(self, sid='s1', chat='chat', uid=42, now=90, db=None):
        return self.q('create_session', (uid, sid, chat, now), db).rowcount

    def test_migration_preserves_history(self):
        self.migrate()
        self.assertEqual(self.db.execute('PRAGMA user_version').fetchone(), (7,))
        self.assertEqual(self.q('read_conversation_messages', (42, 'chat', 0, 16)).fetchall(), [(1, 'm1', 'user', 'fixture', 110)])
        self.assertEqual(self.q('session_integrity').fetchone(), (0,))

    def test_migration_rollback(self):
        with self.assertRaises(sqlite3.OperationalError):
            self.db.executescript('BEGIN;\n' + migration(7) + '\nSELECT * FROM absent;\nCOMMIT;')
        self.db.rollback()
        self.assertEqual(self.db.execute('PRAGMA user_version').fetchone(), (6,))
        self.assertIsNone(self.db.execute("SELECT 1 FROM sqlite_master WHERE name='conversation_session'").fetchone())

    def test_open_survives_reopen_and_close_is_terminal(self):
        self.migrate()
        self.assertEqual(self.create(), 1)
        self.db.commit()
        second = self.connect()
        self.assertEqual(self.q('list_sessions', (42, '', 16), second).fetchall(), [('s1', 'chat', 100, None)])
        self.assertEqual(self.q('close_session', (42, 's1', 90), second).rowcount, 1)
        second.commit()
        self.assertEqual(self.q('list_sessions', (42, '', 16)).fetchall(), [('s1', 'chat', 100, 100)])
        self.assertEqual(self.q('close_session', (42, 's1', 120)).rowcount, 0)
        self.assertEqual(self.create(), 0)

    def test_wrong_uid_and_missing_chat(self):
        self.migrate()
        self.assertEqual(self.create(uid=43), 0)
        self.assertEqual(self.create(chat='missing'), 0)
        self.assertEqual(self.create(), 1)
        self.assertEqual(self.q('close_session', (43, 's1', 120)).rowcount, 0)
        self.assertEqual(self.q('list_sessions', (43, '', 16)).fetchall(), [])

    def test_owner_scope_and_multiple_sessions(self):
        self.migrate()
        self.db.execute("INSERT INTO conversation VALUES('bob','chat',100,NULL)")
        self.db.execute("INSERT INTO conversation_session VALUES('bob','s1','chat',100,NULL)")
        self.create(); self.create('s2')
        self.q('close_session', (42, 's1', 200))
        self.assertEqual(self.q('delete_conversation_v7', (42, 'chat', 90)).rowcount, 0)
        self.q('close_session', (42, 's2', 150))
        self.assertEqual(self.q('delete_conversation_v7', (42, 'chat', 90)).rowcount, 1)
        self.assertEqual(self.db.execute("SELECT deleted_ms FROM conversation WHERE owner_id='alice'").fetchone(), (200,))
        self.assertEqual(self.db.execute("SELECT closed_ms FROM conversation_session WHERE owner_id='bob'").fetchone(), (None,))
        self.assertEqual(self.create('s3'), 0)
        self.assertEqual(self.q('session_integrity').fetchone(), (0,))
        self.assertEqual(self.q('history_snapshot_blocked').fetchone(), (1,))

    def test_direct_sql_guards(self):
        self.migrate(); self.create()
        for statement in ["UPDATE conversation SET deleted_ms=200", "DELETE FROM conversation_session", "UPDATE conversation_session SET conversation_id='other',closed_ms=200", "UPDATE conversation_session SET closed_ms=NULL"]:
            with self.assertRaises(sqlite3.IntegrityError):
                self.db.execute(statement)
        self.q('close_session', (42, 's1', 200))
        for statement in ["UPDATE conversation_session SET closed_ms=NULL", "UPDATE conversation SET deleted_ms=150"]:
            with self.assertRaises(sqlite3.IntegrityError):
                self.db.execute(statement)

    def test_rollback_and_pagination(self):
        self.migrate(); self.create(); self.create('s2'); self.db.commit()
        self.q('close_session', (42, 's1', 200)); self.db.rollback()
        self.assertEqual(self.q('list_sessions', (42, '', 1)).fetchall(), [('s1', 'chat', 100, None)])
        self.assertEqual(self.q('list_sessions', (42, 's1', 1)).fetchall(), [('s2', 'chat', 100, None)])
        self.assertEqual(self.q('list_sessions', (42, 's2', 1)).fetchall(), [])

    def test_integrity_detects_invalid_relationship(self):
        self.migrate(); self.create()
        self.db.execute('DROP TRIGGER conversation_open_session_guard')
        self.db.execute('UPDATE conversation SET deleted_ms=200')
        self.assertEqual(self.q('session_integrity').fetchone(), (1,))

    def test_delete_first_prevents_later_session(self):
        self.migrate()
        self.assertEqual(self.q('delete_conversation_v7', (42, 'chat', 200)).rowcount, 1)
        self.db.commit()
        second = self.connect()
        self.assertEqual(self.create(db=second), 0)


if __name__ == '__main__':
    unittest.main(verbosity=2)
