"""Smoke test staged archive SQL against minimal relational fixture, no real DB."""
from pathlib import Path
import sqlite3

root = Path(__file__).resolve().parents[1] / "crates" / "persistence"
c = sqlite3.connect(":memory:")
c.execute("PRAGMA foreign_keys=ON")
c.executescript("""
CREATE TABLE local_owner(singleton INTEGER PRIMARY KEY, linux_uid INTEGER, owner_id TEXT);
CREATE TABLE conversation(owner_id TEXT, conversation_id TEXT, created_ms INTEGER, deleted_ms INTEGER, PRIMARY KEY(owner_id,conversation_id));
CREATE TABLE conversation_session(owner_id TEXT, session_id TEXT, conversation_id TEXT, PRIMARY KEY(owner_id,session_id));
CREATE TABLE run(owner_id TEXT, run_id TEXT, created_ms INTEGER, PRIMARY KEY(owner_id,run_id));
CREATE TABLE run_session(owner_id TEXT, run_id TEXT, session_id TEXT, PRIMARY KEY(owner_id,run_id));
CREATE TABLE owner_workspace(owner_id TEXT, workspace_id TEXT, PRIMARY KEY(owner_id,workspace_id));
CREATE TABLE owner_project(owner_id TEXT, project_id TEXT, workspace_id TEXT, PRIMARY KEY(owner_id,project_id));
CREATE TABLE conversation_project(owner_id TEXT, conversation_id TEXT, project_id TEXT, PRIMARY KEY(owner_id,conversation_id));
INSERT INTO local_owner VALUES(1,42,'alice');
INSERT INTO conversation VALUES('alice','chat',100,NULL),('alice','other',100,NULL);
INSERT INTO conversation_session VALUES('alice','s','chat');
INSERT INTO run VALUES('alice','run',101);
INSERT INTO run_session VALUES('alice','run','s');
INSERT INTO owner_workspace VALUES('alice','ws'),('alice','other_ws');
INSERT INTO owner_project VALUES('alice','p','ws');
INSERT INTO conversation_project VALUES('alice','chat','p');
""")
c.executescript((root / "migrations/pending/structured_archive.sql").read_text(encoding="utf-8"))
insert, update, read, integrity = (
    (root / "queries" / f"structured_archive_{name}.sql").read_text(encoding="utf-8")
    for name in ("insert", "update", "read", "integrity")
)
p = (42, "alice", "chat", "run", "ws", "p", b"a"*32, b"payload", 102)
assert c.execute(insert, (43,)+p[1:]).fetchone() is None
assert c.execute(insert, p[:2]+("other",)+p[3:]).fetchone() is None
assert c.execute(insert, p[:4]+("other_ws",)+p[5:]).fetchone() is None
assert c.execute(insert, p).fetchone() == (1,)
assert c.execute(insert, p).fetchone() is None
assert c.execute(read, p[:6]).fetchone() == (1,b"a"*32,b"payload",102)
assert c.execute(read, (43,)+p[1:6]).fetchone() is None
assert c.execute(update, p+(2,)).fetchone() is None
assert c.execute(update, p+(1,)).fetchone() == (2,)
assert c.execute(integrity).fetchone() == (0,)
try:
    c.execute("DELETE FROM structured_archive")
    raise AssertionError("deletion guard failed")
except sqlite3.IntegrityError:
    pass
c.execute("UPDATE conversation SET deleted_ms=110 WHERE conversation_id='chat'")
assert c.execute(read, p[:6]).fetchone() is None
assert c.execute(insert, p).fetchone() is None
assert c.execute("SELECT count(*) FROM structured_archive").fetchone() == (0,)
print(f"SQLite {sqlite3.sqlite_version}: 14 smoke assertions passed (minimal fixture)")
c.close()
