"""Tests exercise actual F25 Python tooling, not Rust or release acceptance."""
import hashlib
import importlib.util
import json
from pathlib import Path
import sys
import subprocess
import tempfile
import unittest

sys.dont_write_bytecode = True
ROOT = Path(__file__).resolve().parents[2]
spec = importlib.util.spec_from_file_location('release_preflight', ROOT / 'scripts/release_preflight.py')
p = importlib.util.module_from_spec(spec)
spec.loader.exec_module(p)


class PreflightTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        (self.root / 'a').write_bytes(b'abc')
        self.hash = hashlib.sha256(b'abc').hexdigest()
        (self.root / 'SHA256SUMS').write_text(f'{self.hash}  a\n')

    def test_hash_coverage(self):
        self.assertEqual(p.verify_manifest(self.root, {'a', 'SHA256SUMS'}), 1)

    def test_content_tampering(self):
        (self.root / 'a').write_bytes(b'changed')
        with self.assertRaises(ValueError):
            p.verify_manifest(self.root, {'a', 'SHA256SUMS'})

    def test_missing_manifest_entry(self):
        with self.assertRaises(ValueError):
            p.verify_manifest(self.root, {'a', 'b', 'SHA256SUMS'})

    def test_duplicate_and_case_alias(self):
        for name in ('a', 'A'):
            with self.assertRaises(ValueError):
                p.manifest_entries(f'{self.hash}  a\n{self.hash}  {name}\n')

    def test_bad_manifest_format(self):
        for text in ('', 'bad  a', f'{self.hash}  SHA256SUMS'):
            with self.assertRaises(ValueError):
                p.manifest_entries(text)

    def test_escape_and_git_paths(self):
        for name in ('../a', '/a', 'a/../a', 'a\\b', '.git/config', 'a//b', './a', 'C:a'):
            with self.assertRaises(ValueError):
                p.safe_file(self.root, name)

    def test_symlink(self):
        try:
            (self.root / 'link').symlink_to(self.root / 'a')
        except OSError:
            self.skipTest('symlink creation unavailable')
        with self.assertRaises(ValueError):
            p.safe_file(self.root, 'link')

    def test_index_modes(self):
        self.assertEqual(p.tracked_paths(b'100644 123 0\ta\0'), {'a'})
        for record in (b'120000 123 0\ta\0', b'160000 123 0\ta\0', b'100644 123 2\ta\0'):
            with self.assertRaises(ValueError):
                p.tracked_paths(record)

    def test_matrix_matches_plan(self):
        plan = (ROOT / 'PLAN.md').read_text(encoding='utf-8')
        expected = p.plan_ids(plan) | p.CROSS
        self.assertEqual(len(expected), 84)
        matrix = json.loads((ROOT / 'docs/security/release-gates.json').read_text(encoding='utf-8'))
        self.assertEqual(len(p.validate_matrix(matrix, expected)), 84)
        for bad in ('duplicate', 'missing', 'pass', 'optional'):
            copy = json.loads(json.dumps(matrix))
            if bad == 'duplicate':
                copy['gates'].append(copy['gates'][0])
            elif bad == 'missing':
                copy['gates'].pop()
            elif bad == 'pass':
                copy['gates'][0]['state'] = 'accepted'
            else:
                copy['gates'][0]['scope'] = 'optional'
            with self.assertRaises(ValueError):
                p.validate_matrix(copy, expected)

    def test_duplicate_json_keys(self):
        with self.assertRaises(ValueError):
            json.loads('{"schema":1,"schema":2}', object_pairs_hook=p.unique_object)

    def test_actual_git_preflight(self):
        root = self.root / 'repo'
        root.mkdir()
        for name in ('PLAN.md', 'PENDIENTE.md', 'docs/security/release-gates.json',
                     'docs/security/RELEASE_AUDIT.md'):
            target = root / name
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_bytes((ROOT / name).read_bytes())
        entries = [f'{p.digest(path)}  {path.relative_to(root).as_posix()}'
                   for path in sorted(root.rglob('*')) if path.is_file()]
        (root / 'SHA256SUMS').write_text('\n'.join(entries) + '\n')
        for args in (('init', '-q'), ('add', '.'),
                     ('-c', 'user.name=Fixture', '-c', 'user.email=fixture@localhost',
                      '-c', 'commit.gpgsign=false', 'commit', '-qm', 'fixture')):
            subprocess.run(['git', '-C', str(root), *args], check=True, capture_output=True)
        report = p.preflight(root)
        self.assertTrue(report['checks']['git_clean'])
        self.assertTrue(report['checks']['gate_inventory_complete'])
        self.assertEqual(len(report['open_gates']), 77)
        self.assertEqual(len(report['optional_gates']), 4)
        self.assertEqual(len(report['provider_review_gates']), 3)
        self.assertFalse(report['release_ready'])
        self.assertIn('missing_tracked_lockfile', report['blockers'])
        (root / 'untracked').touch()
        self.assertIn('dirty_checkout', p.preflight(root)['blockers'])
        (root / 'PENDIENTE.md').write_text('tampered')
        self.assertIn('preflight_invalid_or_unavailable', p.preflight(root)['blockers'])

    def test_invalid_repo_denies(self):
        report = p.preflight(self.root)
        self.assertFalse(report['release_ready'])
        self.assertIn('preflight_invalid_or_unavailable', report['blockers'])

    def test_missing_root_denies(self):
        self.assertFalse(p.preflight(self.root / 'absent')['release_ready'])


if __name__ == '__main__':
    unittest.main(verbosity=2)
