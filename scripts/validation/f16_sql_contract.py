"""Independent SQLite experiment, not Rust or production scheduler validation."""
from pathlib import Path
import sqlite3
import tempfile

ROOT = Path(__file__).resolve().parents[2]
SCHEMA = (ROOT / 'crates/persistence/labs/f16/occurrences.sql').read_text()
REV = bytes([1]) * 32
CLAIM = """UPDATE scheduled_occurrence SET state='claimed', attempt=attempt+1, worker=?, lease_until_ms=?
WHERE scope_id=? AND job_id=? AND due_ms=? AND revision=? AND state='pending'
AND ready_ms<=? AND expires_ms>? AND attempt<max_attempts"""
START = """UPDATE scheduled_occurrence SET state='running'
WHERE scope_id=? AND job_id=? AND due_ms=? AND revision=? AND attempt=? AND worker=?
AND state='claimed' AND lease_until_ms>? AND expires_ms>?"""
RELEASE = """UPDATE scheduled_occurrence SET state='failed', worker=NULL, lease_until_ms=NULL
WHERE scope_id=? AND job_id=? AND due_ms=? AND revision=? AND attempt=? AND worker=?
AND state IN ('running','cancel_requested','unknown')"""

def insert(db, scope, job, due):
    db.execute("INSERT INTO scheduled_occurrence(scope_id,job_id,due_ms,revision,state,max_attempts,ready_ms,expires_ms) VALUES (?,?,?,?,'pending',2,?,100)", (scope,job,due,REV,due))

def claim(db, scope, job, due, worker, now):
    return db.execute(CLAIM,(worker,now+20,scope,job,due,REV,now,now)).rowcount

def state(db, scope, job, due):
    return db.execute('SELECT state, attempt FROM scheduled_occurrence WHERE scope_id=? AND job_id=? AND due_ms=?',(scope,job,due)).fetchone()

def reject_constraint(fn):
    try:
        fn()
    except sqlite3.IntegrityError:
        return
    raise AssertionError('expected integrity constraint')

with tempfile.TemporaryDirectory() as temp:
    path = Path(temp)/'scheduler.sqlite'
    db=sqlite3.connect(path, isolation_level=None)
    assert db.execute('PRAGMA journal_mode=WAL').fetchone()[0]=='wal'
    db.executescript(SCHEMA)
    insert(db,'scope','a',10); insert(db,'scope','a',20); insert(db,'scope','b',10); insert(db,'other','a',10)
    reject_constraint(lambda: insert(db,'scope','a',10))
    assert claim(db,'scope','a',10,'w',9)==0
    assert claim(db,'missing','a',10,'w',10)==0
    db.execute('BEGIN IMMEDIATE')
    assert claim(db,'scope','a',10,'w',10)==1
    peer=sqlite3.connect(path, isolation_level=None,timeout=0)
    try:
        claim(peer,'scope','a',10,'peer',10)
    except sqlite3.OperationalError as error:
        assert 'locked' in str(error)
    else:
        raise AssertionError('second writer acquired uncommitted claim')
    db.execute('COMMIT')
    assert claim(peer,'scope','a',10,'peer',10)==0
    reject_constraint(lambda: claim(peer,'scope','a',20,'peer',20))
    reject_constraint(lambda: claim(peer,'scope','b',10,'w',10))
    assert state(peer,'other','a',10)==('pending',0)
    assert db.execute(START,('scope','a',10,REV,0,'w',10,10)).rowcount==0
    assert db.execute(START,('scope','a',10,REV,1,'w',10,10)).rowcount==1
    print('PASS unique occurrence, scoped conditional claim, competing writers, job/worker exclusion, attempt fencing')
    peer.close(); db.close()
    db=sqlite3.connect(path,isolation_level=None)
    # Simulate host recovery after database reopen. This is not a process crash test.
    db.execute("UPDATE scheduled_occurrence SET state='unknown' WHERE scope_id=? AND state IN ('claimed','running','cancel_requested')",('scope',))
    assert state(db,'scope','a',10)==('unknown',1)
    assert claim(db,'scope','a',10,'w2',40)==0
    reject_constraint(lambda: claim(db,'scope','a',20,'w2',40))
    assert db.execute(RELEASE,('scope','a',10,REV,2,'w')).rowcount==0
    assert db.execute(RELEASE,('scope','a',10,REV,1,'w')).rowcount==1
    assert claim(db,'scope','a',10,'w2',40)==0
    assert claim(db,'scope','a',20,'w2',40)==1
    assert db.execute('PRAGMA integrity_check').fetchone()==('ok',)
    print('PASS durable reopen, unknown quarantine, exact release, no replay of terminal occurrence')
    db.close()
print(f'SQLite {sqlite3.sqlite_version}. Isolated schema and Python SQL only; no Rust, host fencing, crash kill, provider or DST validation.')
