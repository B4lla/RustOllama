"""Exercise production SQL and Linux validation gate, not Rust/SQLx or CI runners."""
import os
from pathlib import Path
import shutil
import sqlite3
import subprocess
import tempfile
import unittest
from f01_history import migration, sql

ROOT = Path(__file__).resolve().parents[2]

class Integration(unittest.TestCase):
    def test_all_legacy_sql_migration_paths(self):
        for version in range(1, 41):
            with self.subTest(version=version), tempfile.TemporaryDirectory() as tmp:
                db = sqlite3.connect(Path(tmp) / 'fixture.sqlite3')
                try:
                    db.execute('PRAGMA foreign_keys=ON')
                    db.executescript('BEGIN;\n' + '\n'.join(migration(i) for i in range(1, version + 1)) + f'\nPRAGMA user_version={version};\nCOMMIT;')
                    db.execute("INSERT INTO setting VALUES(0,'global','language','es')")
                    db.commit()
                    db.executescript('BEGIN;\n' + '\n'.join(migration(i) for i in range(version + 1, 42)) + '\nPRAGMA user_version=41;')
                    self.assertEqual(db.execute('PRAGMA integrity_check(1)').fetchone(), ('ok',))
                    self.assertIsNone(db.execute('PRAGMA foreign_key_check').fetchone())
                    for q in ['journal_integrity','history_integrity','session_integrity','catalog_integrity','run_session_integrity','owner_preference_integrity','maintenance_history_integrity','maintenance_window_integrity','maintenance_cancel_reason_integrity','cas_metadata_integrity','revision_metadata_integrity','scheduler_metadata_integrity','question_metadata_integrity','tool_authority_integrity','context_ledger_integrity','retrieval_metadata_integrity','extension_catalog_integrity','provider_metadata_integrity','node_resource_integrity','delegation_memory_integrity','workspace_sync_integrity','test_job_integrity','model_weight_binding_integrity','retrieval_workspace_binding_integrity','context_attachment_binding_integrity','context_compaction_policy_integrity','connector_schema_binding_integrity','connector_call_binding_integrity','delegated_placement_integrity','delegated_inputs_context_integrity','delegation_workflow_integrity','workspace_manifest_integrity','test_managed_lifecycle_integrity','workspace_receive_integrity','node_workspace_authority_integrity','credential_broker_integrity','cas_quota_retention_integrity']:
                        self.assertEqual(db.execute(sql(q)).fetchone(), (0,))
                    db.commit()
                    self.assertEqual(db.execute('PRAGMA user_version').fetchone(), (41,))
                    self.assertEqual(db.execute('SELECT value FROM setting').fetchone(), ('es',))
                finally:
                    db.close()

    def test_ddl_rollback_after_late_collision(self):
        db = sqlite3.connect(':memory:')
        try:
            db.executescript(migration(1) + '\nPRAGMA user_version=1; CREATE TABLE owner_preference(sentinel TEXT); INSERT INTO owner_preference VALUES(\'keep\');')
            with self.assertRaises(sqlite3.OperationalError):
                db.executescript('BEGIN;\n' + '\n'.join(migration(i) for i in range(2, 27)))
            db.rollback()
            self.assertEqual(db.execute('PRAGMA user_version').fetchone(), (1,))
            self.assertEqual(db.execute('SELECT sentinel FROM owner_preference').fetchone(), ('keep',))
            self.assertEqual(db.execute("SELECT count(*) FROM sqlite_schema WHERE name IN ('product_preference','run_session','owner_preference_scope')").fetchone(), (0,))
        finally:
            db.close()

    @unittest.skipUnless(os.name == 'posix' and shutil.which('bash') and shutil.which('git'), 'requires Bash/Git')
    def test_linux_lock_gate_refuses_missing_untracked_modified(self):
        # Stub cargo only to reach the real shell guard without a toolchain.
        # It exits 91 if invoked: no stage of Rust validation is simulated.
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp); (root/'scripts').mkdir(); (root/'bin').mkdir()
            shutil.copyfile(ROOT/'scripts/validate.sh',root/'scripts/validate.sh')
            stub = root/'bin/cargo'; stub.write_text('#!/bin/sh\nexit 91\n'); stub.chmod(0o700)
            env = dict(os.environ, PATH=str(root/'bin')+os.pathsep+os.environ['PATH'])
            def git(*args):
                subprocess.run(['git',*args],cwd=root,check=True,capture_output=True)
            def validate():
                return subprocess.run(['bash','scripts/validate.sh'],cwd=root,env=env,capture_output=True,text=True,timeout=10)
            git('init','-q'); git('config','user.name','fixture'); git('config','user.email','fixture@localhost')
            result=validate(); self.assertEqual(result.returncode,2); self.assertIn('Missing Cargo.lock',result.stderr)
            lock=root/'Cargo.lock'; lock.write_text('fixture only\n')
            result=validate(); self.assertEqual(result.returncode,2); self.assertIn('not tracked',result.stderr)
            git('add','Cargo.lock'); git('commit','-qm','fixture')
            lock.write_text('modified\n')
            result=validate(); self.assertEqual(result.returncode,2); self.assertIn('differs from HEAD',result.stderr)

if __name__ == '__main__':
    unittest.main()
