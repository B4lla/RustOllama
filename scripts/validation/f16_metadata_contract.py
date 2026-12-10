"""Independent SQL fixtures; not valid complete Rust wire or real grants."""
import json
import sqlite3
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2] / "crates/persistence/labs/f16"
def sql(name):
    return (ROOT / (name + ".sql")).read_text(encoding="utf-8")

class MetadataContract(unittest.TestCase):
    def setUp(self):
        self.db = sqlite3.connect(":memory:")
        self.addCleanup(self.db.close)
        self.db.execute("PRAGMA foreign_keys=ON")
        for name in ("checkpoint", "checkpoint_v2", "checkpoint_v3"):
            self.db.executescript(sql(name))
        self.db.execute("INSERT INTO scheduler_lab_meta_boundary VALUES(1,NULL)")
        self.db.commit()

    def payload(self, g, revoked=False, through=20):
        return json.dumps({"generation":g,"jobs":[{
            "job":{"id":"a","revision":[1]*32}, "paused":False,
            "records":[{"occurrence":{"due_ms":10,"latest_start_ms":15},"state":"Pending","attempt":0,"lease":None}],
            "plan":{"zone":"UTC","rule":"FREQ=DAILY","tzdb_version":"fixture","through_ms":through},
            "control":{"budget":{"total_tokens":100,"total_runtime_ms":100},"epoch":0,"charged_tokens":0,"charged_runtime_ms":0,
                "grants":{"g":{"reference":{"id":"g","due_ms":10,"valid_until_ms":90},"revoked":revoked}}}
        }],"shared":{"budget":{"total_tokens":100,"total_runtime_ms":100},"draining":False}}).encode()

    def commit(self,g,payload,category="register",detail="register"):
        with self.db:
            self.db.execute("INSERT INTO scheduler_lab_checkpoint VALUES(1,?) ON CONFLICT(singleton) DO UPDATE SET payload=excluded.payload",(payload,))
            self.db.execute("INSERT INTO scheduler_lab_generation VALUES(?,?,?,?,?,?,?)",(g,"initial" if g==1 else "transition",category,None,0,0,b"x"*32))
            self.db.execute("INSERT INTO scheduler_lab_operation_detail VALUES(?,?)",(g,detail))
            for name in ("checkpoint_sync","checkpoint_meta_sync"):
                for stmt in sql(name).split(";"):
                    if stmt.strip(): self.db.execute(stmt)
            if self.db.execute(sql("checkpoint_meta_integrity")).fetchone() != (0,):
                raise sqlite3.IntegrityError("metadata integrity")

    def test_calendar_and_grant_history(self):
        self.commit(1,self.payload(1))
        self.commit(2,self.payload(2,through=30),detail="extend_horizon")
        self.commit(3,self.payload(3,revoked=True,through=30),"cancel","revoke_grant_ref")
        self.commit(4,self.payload(4,revoked=True,through=30),"cancel","revoke_grant_ref")
        self.assertEqual(self.db.execute("SELECT covered_until FROM scheduler_lab_calendar").fetchone(),(30,))
        self.assertEqual(self.db.execute("SELECT revoked FROM scheduler_lab_grant").fetchone(),(1,))
        self.assertEqual(self.db.execute("SELECT count(*) FROM scheduler_lab_meta_event WHERE kind='grant'").fetchone(),(2,))

    def test_revocation_and_cursor_cannot_reverse(self):
        self.commit(1,self.payload(1,True,30))
        for payload in (self.payload(2,False,30),self.payload(2,True,20)):
            with self.assertRaises(sqlite3.IntegrityError): self.commit(2,payload)
        self.assertEqual(self.db.execute("SELECT max(generation) FROM scheduler_lab_generation").fetchone(),(1,))

    def test_missing_projection_and_detail_mismatch(self):
        self.commit(1,self.payload(1))
        with self.assertRaises(sqlite3.IntegrityError): self.commit(2,self.payload(2),"cancel","extend_horizon")
        v=json.loads(self.payload(2));del v["jobs"][0]["plan"]
        with self.assertRaises(sqlite3.IntegrityError): self.commit(2,json.dumps(v).encode())
        self.assertEqual(self.db.execute("SELECT max(generation) FROM scheduler_lab_generation").fetchone(),(1,))

if __name__=="__main__":
    unittest.main()
