#!/usr/bin/env python3
"""Independent SQLite-level checks of the actual migration and selected Rust SQL.
Not an execution of SQLx, Rust, daemon, or platform file locks.
"""
from contextlib import closing
from pathlib import Path
import re
import sqlite3
import tempfile

ROOT = Path(__file__).resolve().parents[2]
MIGRATION = (ROOT / 'crates/persistence/migrations/0001_initial.sql').read_text()


def sql_from(file: str, prefix: str) -> str:
    source = (ROOT / 'crates/persistence/src' / file).read_text()
    # Rust normal string with escaped physical newline and indentation.
    candidates = re.findall(r'"((?:[^"\\]|\\[\s\S])*)"', source)
    matches = [re.sub(r'\\\n\s*', '', s) for s in candidates if s.startswith(prefix)]
    assert len(matches) == 1, (file, prefix, len(matches))
    return matches[0]


def fail_constraint(db, sql, args=()):
    try:
        db.execute(sql, args)
    except sqlite3.IntegrityError:
        return
    raise AssertionError(f'constraint not enforced: {sql}')


def main():
    print(f'SQLite {sqlite3.sqlite_version} / Python adapter (independent of Rust)')
    with tempfile.TemporaryDirectory() as d:
        p = Path(d)
        db = sqlite3.connect(p / 'state.sqlite3', isolation_level=None)
        try:
            db.execute('PRAGMA foreign_keys=ON')
            assert db.execute('PRAGMA journal_mode=WAL').fetchone()[0] == 'wal'
            db.executescript('BEGIN;\n' + MIGRATION + '\nPRAGMA user_version=1;\nCOMMIT;')
            assert db.execute('PRAGMA user_version').fetchone() == (1,)
            print('PASS migration, STRICT tables, WAL and schema version')
            register = sql_from('settings.rs', 'INSERT INTO scope(kind,id,parent_kind,parent_id)')
            setting = sql_from('settings.rs', 'INSERT INTO setting(scope_kind,scope_id,key,value)')
            resolve = sql_from('settings.rs', 'WITH RECURSIVE chain')
            for row in [(1,'w',0,'global'), (1,'other',0,'global'), (2,'p',1,'w'), (3,'s',2,'p')]:
                db.execute(register, row)
            fail_constraint(db, register, (2,'bad',0,'global'))
            fail_constraint(db, register, (2,'missing',1,'nope'))
            fail_constraint(db, register, (1,'../escape',0,'global'))
            for row in [(0,'global','theme','system'), (1,'w','theme','dark'), (2,'p','theme','light'), (3,'s','theme','dark')]:
                db.execute(setting, row)
            fail_constraint(db, setting, (0,'global','api_key','secret-canary'))
            assert db.execute(resolve, (3,'s','theme')).fetchone() == ('dark',3)
            assert db.execute(resolve, (1,'other','theme')).fetchone() == ('system',0)
            db.execute('DELETE FROM setting WHERE scope_kind=3 AND scope_id=\'s\' AND key=\'theme\'')
            assert db.execute(resolve, (3,'s','theme')).fetchone() == ('light',2)
            print('PASS scope hierarchy, isolation, precedence, typed settings constraints')
            insert_run = sql_from('events.rs', 'INSERT INTO run(owner_id,run_id,correlation_id')
            insert_event = sql_from('events.rs', 'INSERT INTO run_event(owner_id,run_id,seq,timestamp_ms,version_major,version_minor,origin,state) VALUES')
            update = sql_from('events.rs', 'UPDATE run SET last_ms=?')
            replay = sql_from('events.rs', 'SELECT r.correlation_id,r.created_ms,e.seq')
            for owner, r in [('one','r'),('two','r'),('one','done')]:
                db.execute('BEGIN')
                db.execute(insert_run, (owner,r,'corr',100,101,1,'queued'))
                db.execute(insert_event, (owner,r,1,101,'local','queued'))
                db.execute('COMMIT')
            for r,state in [('r','model'),('done','completed')]:
                db.execute('BEGIN')
                db.execute(update, (102,2,state,'one',r,1))
                db.execute(insert_event, ('one',r,2,102,'local',state))
                db.execute('COMMIT')
            fail_constraint(db, insert_event, ('one','r',2,103,'local','model'))
            assert len(db.execute(replay, ('one','r',0,10)).fetchall()) == 2
            assert len(db.execute(replay, ('two','r',0,10)).fetchall()) == 1
            assert db.execute(replay, ('other','r',0,10)).fetchall() == []
            print('PASS event uniqueness, owner-scoped replay and bound queries')
            recover_insert = sql_from('events.rs', 'INSERT INTO run_event(owner_id,run_id,seq,timestamp_ms,version_major,version_minor,origin,state) \\')
            recover_update = sql_from('events.rs', 'UPDATE run SET last_seq=last_seq+1')
            db.execute('BEGIN')
            assert db.execute(recover_insert, (99,)).rowcount == 1
            assert db.execute(recover_update, (99,)).rowcount == 1
            db.execute('ROLLBACK')
            assert db.execute('SELECT state FROM run WHERE owner_id=\'one\' AND run_id=\'r\'').fetchone() == ('model',)
            assert len(db.execute(replay, ('one','r',0,10)).fetchall()) == 2
            db.execute('BEGIN')
            assert db.execute(recover_insert, (99,)).rowcount == 1
            assert db.execute(recover_update, (99,)).rowcount == 1
            db.execute('COMMIT')
            assert db.execute(recover_insert, (150,)).rowcount == 0
            assert db.execute(recover_update, (150,)).rowcount == 0
            assert db.execute(replay, ('one','r',2,10)).fetchone()[2:] == (3,102,'local','interrupted',1,0)
            assert db.execute('SELECT state FROM run WHERE owner_id=\'two\'').fetchone() == ('queued',)
            print('PASS transactional rollback, recovery and idempotence')
            backup = p / 'backup.sqlite3'
            backup.touch()  # equivalent to the empty temp file in storage.rs
            db.execute('VACUUM INTO ?', (str(backup),))
            db.execute(setting, (0,'global','theme','light'))
            check = sqlite3.connect(backup.as_uri() + '?mode=ro', uri=True)
            try:
                assert check.execute('PRAGMA integrity_check').fetchall() == [('ok',)]
                assert check.execute('PRAGMA foreign_key_check').fetchall() == []
                assert check.execute('PRAGMA user_version').fetchone() == (1,)
                assert check.execute(resolve, (0,'global','theme')).fetchone() == ('system',0)
                assert check.execute(replay, ('one','r',2,10)).fetchone()[2:] == (3,102,'local','interrupted',1,0)
                restored = p / 'restored.sqlite3'
                restored.touch()
                check.execute('VACUUM INTO ?', (str(restored),))
                with closing(sqlite3.connect(restored)) as rdb:
                    assert rdb.execute('PRAGMA integrity_check').fetchall() == [('ok',)]
                    assert rdb.execute('PRAGMA user_version').fetchone() == (1,)
                    assert rdb.execute(resolve, (0,'global','theme')).fetchone() == ('system',0)
            finally:
                check.close()
            print('PASS VACUUM INTO from WAL, read-only snapshot, restore SQL and integrity')
        finally:
            db.close()


if __name__ == '__main__':
    main()
