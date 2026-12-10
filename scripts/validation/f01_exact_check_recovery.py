"""Exercise the actual recovery queries over disposable SQLite fixtures."""
import sqlite3
import unittest
from pathlib import Path

PERSISTENCE = Path(__file__).resolve().parents[2] / "crates" / "persistence"
MIGRATIONS = PERSISTENCE / "migrations"
QUERIES = PERSISTENCE / "queries"


def fixture(legacy=False):
    db = sqlite3.connect(":memory:")
    db.execute("PRAGMA foreign_keys = ON")
    db.executescript((MIGRATIONS / "0005_maintenance_jobs.sql").read_text())
    if legacy:
        db.execute("INSERT INTO maintenance_job VALUES ('check', 'integrity_check',"
                   " 'running', 100, 110, 110)")
    for name in ("0011_maintenance_history.sql", "0012_maintenance_windows.sql",
                 "0013_maintenance_cancel_reason.sql"):
        db.executescript((MIGRATIONS / name).read_text())
    db.execute("INSERT INTO maintenance_job VALUES ('queued', 'integrity_check',"
               " 'queued', 100, 100, NULL, NULL)")
    if not legacy:
        db.execute("INSERT INTO maintenance_job VALUES ('check', 'integrity_check',"
                   " 'queued', 100, 100, NULL, NULL)")
        db.execute("UPDATE maintenance_job SET state='running', started_ms=110,"
                   " updated_ms=110 WHERE job_id='check'")
    db.commit()
    return db


def query(db, name, *params):
    return db.execute((QUERIES / f"{name}.sql").read_text(), params)


class ExactRecovery(unittest.TestCase):
    def setUp(self):
        self.db = fixture()
        self.addCleanup(self.db.close)

    def test_preview_and_drift_do_not_mutate(self):
        self.assertEqual(query(self.db, "preview_check_recovery", "check").fetchone(),
                         (110, 110, 2, 0))
        self.assertIsNone(query(self.db, "preview_check_recovery", "queued").fetchone())
        for args in ((111, 110, 2), (110, 111, 2), (110, 110, 1)):
            self.assertEqual(query(self.db, "recover_check_job_exact", 120,
                                   "check", *args).rowcount, 0)
        self.assertEqual(query(self.db, "preview_check_recovery", "check").fetchone(),
                         (110, 110, 2, 0))
        self.assertEqual(self.db.execute("SELECT count(*) FROM maintenance_history").fetchone(),
                         (3,))

    def test_recovery_preserves_time_floor_and_never_replays(self):
        self.assertEqual(query(self.db, "recover_check_job_exact", 5,
                               "check", 110, 110, 2).rowcount, 1)
        self.assertEqual(query(self.db, "read_check_recovery_receipt", "check", 3, 110).fetchone(),
                         (110,))
        self.assertEqual(query(self.db, "recover_check_job_exact", 130,
                               "check", 110, 110, 2).rowcount, 0)
        self.assertIsNone(query(self.db, "preview_check_recovery", "check").fetchone())
        self.assertEqual(self.db.execute("SELECT state FROM maintenance_job"
                                         " WHERE job_id='queued'").fetchone(), ("queued",))

    def test_legacy_baseline_at_sequence_one_can_recover(self):
        db = fixture(legacy=True)
        self.addCleanup(db.close)
        self.assertEqual(query(db, "preview_check_recovery", "check").fetchone(),
                         (110, 110, 1, 0))
        self.assertEqual(query(db, "recover_check_job_exact", 130,
                               "check", 110, 110, 1).rowcount, 1)
        self.assertEqual(query(db, "read_check_recovery_receipt", "check", 2, 110).fetchone(),
                         (130,))

    def test_corrupt_projection_is_rejected(self):
        self.db.execute("DROP TRIGGER maintenance_history_update_guard")
        self.db.execute("UPDATE maintenance_history SET recorded_ms=112"
                        " WHERE job_id='check' AND seq=2")
        self.assertEqual(query(self.db, "preview_check_recovery", "check").fetchone(),
                         (110, 110, 2, 1))
        self.assertEqual(query(self.db, "recover_check_job_exact", 130,
                               "check", 110, 110, 2).rowcount, 0)

    def test_journal_failure_rolls_back_projection(self):
        self.db.execute("CREATE TRIGGER test_fail_unknown BEFORE INSERT ON maintenance_history"
                        " WHEN NEW.state='unknown' BEGIN SELECT RAISE(ABORT, 'fixture'); END")
        with self.assertRaises(sqlite3.IntegrityError):
            with self.db:
                query(self.db, "recover_check_job_exact", 130, "check", 110, 110, 2)
        self.assertEqual(query(self.db, "preview_check_recovery", "check").fetchone(),
                         (110, 110, 2, 0))
        self.assertIsNone(query(self.db, "read_check_recovery_receipt", "check", 3, 110).fetchone())


if __name__ == "__main__":
    unittest.main()
