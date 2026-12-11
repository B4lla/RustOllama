"""SQLite-only checks for the candidate, no SDK or product integration."""
import sqlite3
import sys
import tempfile
from pathlib import Path

SQL = Path(sys.argv[1]).read_text(encoding="utf-8")

def rejected(db, query, params=()):
    try:
        db.execute(query, params)
    except sqlite3.IntegrityError:
        return
    raise AssertionError("unsafe transition accepted")

with tempfile.TemporaryDirectory() as tmp:
    path = Path(tmp) / "fixture.sqlite"
    db = sqlite3.connect(path, isolation_level=None)
    db.execute("PRAGMA foreign_keys=ON")
    db.execute("PRAGMA recursive_triggers=ON")
    db.executescript(SQL)
    rejected(db, "INSERT INTO tool_permission_v1 VALUES('owner','ws',1,'[]')")
    db.execute("INSERT INTO tool_permission_v1 VALUES('owner','ws',0,'[]')")
    rejected(db, "UPDATE tool_permission_v1 SET revision=2")
    db.execute("UPDATE tool_permission_v1 SET revision=1")
    rejected(db, "UPDATE tool_permission_v1 SET revision=0")
    rejected(db, "DELETE FROM tool_permission_v1")
    insert = "INSERT INTO tool_intent_v1(fingerprint,owner,workspace,project,conversation,run,call_id,revision,intent) VALUES(?, 'owner','ws','',?,'run',1,?,'[]')"
    a, b, c = (bytes([n])*32 for n in (1, 2, 3))
    rejected(db, insert, (a, 'chat', 2))
    db.execute(insert, (a, 'chat', 1))
    rejected(db, insert, (b, 'chat', 1))
    db.execute(insert, (c, 'other', 1))
    rejected(db, "UPDATE tool_intent_v1 SET intent='[1]' WHERE fingerprint=?", (a,))
    db.close()
    db = sqlite3.connect(path, isolation_level=None)
    db.execute("PRAGMA foreign_keys=ON")
    db.execute("PRAGMA recursive_triggers=ON")
    assert db.execute("SELECT count(*) FROM tool_intent_v1 WHERE conversation='chat' AND outcome IS NULL").fetchone() == (1,)
    db.execute("UPDATE tool_permission_v1 SET revision=2")
    terminal = "UPDATE tool_intent_v1 SET outcome=?, evidence=?, output_hash=zeroblob(32), output_bytes=0 WHERE fingerprint=?"
    rejected(db, terminal, ('completed', 'e1', a))
    db.execute(terminal, ('ambiguous', 'e1', a))
    rejected(db, terminal, ('ambiguous', 'e1', c))
    rejected(db, terminal, ('ambiguous', 'e2', a))
    rejected(db, "DELETE FROM tool_intent_v1 WHERE fingerprint=?", (a,))
    rejected(db, insert, (a, 'chat', 2))
    db.execute(insert, (b, 'chat', 2))
    # REPLACE must not erase a tombstone or bypass the unresolved/evidence indexes,
    # even with recursive triggers disabled on a cooperating test connection.
    db.execute("PRAGMA recursive_triggers=OFF")
    rejected(db, "INSERT OR REPLACE INTO tool_permission_v1 VALUES('owner','ws',0,'[]')")
    replace = insert.replace("INSERT INTO", "INSERT OR REPLACE INTO", 1)
    rejected(db, replace, (a, 'chat', 2))
    rejected(db, replace, (bytes([4])*32, 'chat', 2))
    rejected(db, terminal.replace("UPDATE ", "UPDATE OR REPLACE ", 1), ('ambiguous', 'e1', c))
    history = "SELECT sequence, fingerprint FROM tool_intent_v1 WHERE owner=? AND workspace=? AND project=? AND conversation=? AND (? IS NULL OR sequence < ?) ORDER BY sequence DESC LIMIT ?"
    params = ('owner','ws','','chat')
    rows = db.execute(history, (*params,None,None,2)).fetchall()
    assert [r[1] for r in rows] == [b, a]
    db.execute("VACUUM")
    assert db.execute(history, (*params,None,None,2)).fetchall() == rows
    assert db.execute(history, (*params,rows[0][0],rows[0][0],1)).fetchall() == rows[1:]
    assert db.execute("PRAGMA integrity_check").fetchone() == ('ok',)
    assert not db.execute("PRAGMA foreign_key_check").fetchall()
    db.close()
print(f"PASS SQLite {sqlite3.sqlite_version}: CAS, scope, restart, duplicate, immutable terminal, revocation, stable pagination, REPLACE, integrity")
