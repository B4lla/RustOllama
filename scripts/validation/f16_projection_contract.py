"""Independent SQL projection tests. Written, not executed; no production DB."""
import json
import sqlite3
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2] / "crates/persistence/labs/f16"
def sql(name):
    return (ROOT / (name + ".sql")).read_text(encoding="utf-8")

class ProjectionContract(unittest.TestCase):
    def setUp(self):
        self.db = sqlite3.connect(":memory:")
        self.addCleanup(self.db.close)
        self.db.execute("PRAGMA foreign_keys=ON")
        self.db.executescript(sql("checkpoint"))
        self.db.executescript(sql("checkpoint_v2"))

    def payload(self, g, state="Pending", attempt=0, worker=None, paused=False):
        record = {"occurrence":{"due_ms":10,"latest_start_ms":20},"state":state,
                  "attempt":attempt,"lease":None if worker is None else {"worker":worker},
                  "retry_at":10,"lease_until":50 if worker else 0,"run_until":0}
        return json.dumps({"generation":g,"jobs":[{"job":{"id":"a","revision":[1]*32},
                           "paused":paused,"records":[record]}]}).encode()

    def commit(self, g, payload, source="transition"):
        # SQL-only fixture, not a valid complete Rust wire or authorization.
        self.db.execute("BEGIN")
        try:
            self.db.execute("INSERT INTO scheduler_lab_checkpoint VALUES(1,?) ON CONFLICT(singleton) DO UPDATE SET payload=excluded.payload",(payload,))
            self.db.execute("INSERT INTO scheduler_lab_generation VALUES(?,?,?,?,?,?,?)",
                            (g,source,"baseline" if source=="baseline" else "unspecified",None,0,0,b"x"*32))
            if self.db.execute(sql("checkpoint_projection_guard")).fetchone() != (0,):
                raise sqlite3.IntegrityError("projection guard")
            # Each semicolon is a statement terminator in this static script.
            for stmt in sql("checkpoint_sync").split(";"):
                if stmt.strip(): self.db.execute(stmt)
            if self.db.execute(sql("checkpoint_integrity")).fetchone() != (0,):
                raise sqlite3.IntegrityError("projection integrity")
            self.db.commit()
        except Exception:
            self.db.rollback()
            raise

    def test_retry_history_and_no_duplicate_noop(self):
        self.commit(1,self.payload(1), "initial")
        self.commit(2,self.payload(2,"Claimed",1,"w"))
        self.commit(3,self.payload(3,"Pending",1))
        self.commit(4,self.payload(4,"Claimed",2,"w2"))
        self.commit(5,self.payload(5,"Unknown",2,"w2"))
        self.commit(6,self.payload(6,"Failed",2))
        self.commit(7,self.payload(7,"Failed",2))
        self.assertEqual(self.db.execute("SELECT attempt,worker FROM scheduler_lab_attempt ORDER BY attempt").fetchall(),[(1,"w"),(2,"w2")])
        self.assertEqual(self.db.execute("SELECT state FROM scheduler_lab_occurrence_event ORDER BY generation").fetchall(),
                         [(s,) for s in ("Pending","Claimed","Pending","Claimed","Unknown","Failed")])
        self.assertEqual(self.db.execute("SELECT count(*) FROM scheduler_lab_generation").fetchone(),(7,))

    def test_terminal_replay_and_config_mutation_roll_back(self):
        self.commit(1,self.payload(1),"initial")
        self.commit(2,self.payload(2,"Cancelled"))
        with self.assertRaises(sqlite3.IntegrityError): self.commit(3,self.payload(3,"Claimed",1,"w"))
        v=json.loads(self.payload(3,"Cancelled"))
        v["jobs"][0]["job"]["revision"]=[2]*32
        with self.assertRaises(sqlite3.IntegrityError): self.commit(3,json.dumps(v).encode())
        self.assertEqual(self.db.execute("SELECT max(generation) FROM scheduler_lab_generation").fetchone(),(2,))
        self.assertEqual(self.db.execute("SELECT state FROM scheduler_lab_occurrence").fetchone(),("Cancelled",))

    def test_baseline_and_append_only_guards(self):
        self.commit(7,self.payload(7,"Failed",2),"baseline")
        self.assertEqual(self.db.execute("SELECT attempt,worker,baseline FROM scheduler_lab_attempt").fetchall(),[(2,None,1)])
        for table in ("generation","revision","attempt","job_event","occurrence_event"):
            with self.assertRaises(sqlite3.IntegrityError): self.db.execute("DELETE FROM scheduler_lab_"+table)
        self.assertEqual(self.db.execute(sql("checkpoint_integrity")).fetchone(),(0,))

    def test_pause_event_and_inconsistent_projection(self):
        self.commit(1,self.payload(1),"initial")
        self.commit(2,self.payload(2,paused=True))
        self.commit(3,self.payload(3,paused=True))
        self.assertEqual(self.db.execute("SELECT paused FROM scheduler_lab_job_event ORDER BY generation").fetchall(),[(0,),(1,)])
        self.db.execute("UPDATE scheduler_lab_job SET paused=0")
        self.assertEqual(self.db.execute(sql("checkpoint_integrity")).fetchone(),(1,))

    def test_active_job_and_worker_indexes(self):
        self.commit(1,self.payload(1),"initial")
        self.commit(2,self.payload(2,"Claimed",1,"w"))
        # A second occurrence of the same job must not be active.
        with self.assertRaises(sqlite3.IntegrityError):
            self.db.execute("""INSERT INTO scheduler_lab_occurrence
                VALUES('a',20,30,'Running',1,'{"lease":{"worker":"other"}}')""")
        self.db.execute("INSERT INTO scheduler_lab_job VALUES('b','[]',0,1)")
        # An active worker also cannot occupy another job.
        with self.assertRaises(sqlite3.IntegrityError):
            self.db.execute("""INSERT INTO scheduler_lab_occurrence
                VALUES('b',10,20,'Unknown',1,'{"lease":{"worker":"w"}}')""")
        self.db.rollback()

if __name__=="__main__": unittest.main()
