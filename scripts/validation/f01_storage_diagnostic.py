"""Independent Linux filesystem observations and source contract checks; no Rust execution."""
import os
import stat
import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
SOURCE = (ROOT / 'bins/ai-daemon/src/storage_diagnostic.rs').read_text()
MAIN = (ROOT / 'bins/ai-daemon/src/main.rs').read_text()


class Contract(unittest.TestCase):
    def test_observation_only(self):
        production = SOURCE.split('#[cfg(test)]')[0]
        for forbidden in ('fs::write(', 'fs::create_dir', 'OpenOptions', 'remove_file(', 'Instance::', 'Command::', 'fs::read_dir('):
            self.assertNotIn(forbidden, production)
        self.assertIn('backup_authorized=false', production)
        self.assertIn('backup_service=unavailable', production)
        self.assertIn('ai_ipc::linux::checked_directory(dir)?', production)
        self.assertIn('mod storage_diagnostic;', MAIN)
        self.assertIn('storage_diagnostic::report(Path::new(dir), Some(Path::new(target)))?', MAIN)

    def test_candidate_guards(self):
        for guard in ('source.mount.kind == MountKind::LocalCandidate', 'target.mount.kind == MountKind::LocalCandidate',
                      '!target.mount.read_only',
                      'target.available >= state.observed_bytes', 'disjoint(&source.path, &target.path',
                      'target.meta.mode() & 0o7777 == 0o700', 'MOUNTINFO_LIMIT + 1',
                      'meta.nlink() != 1', 'checked_add(meta.len())'):
            self.assertIn(guard, SOURCE)
        self.assertRegex(SOURCE, r'state\.database_present\s*&&\s*state\.private_modes')

    @unittest.skipUnless(sys.platform.startswith('linux'), 'Linux filesystem observation only')
    def test_modes_links_sizes_and_space(self):
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp)
            data = base / 'data'; data.mkdir(mode=0o700)
            target = base / 'backup'; target.mkdir(mode=0o700)
            db = data / 'state.sqlite3'
            db.write_bytes(b'123456789'); db.chmod(0o600)
            self.assertEqual(db.stat().st_size, 9)
            self.assertEqual(stat.S_IMODE(db.stat().st_mode), 0o600)
            self.assertNotEqual(data.stat().st_ino, target.stat().st_ino)
            wal = data / 'state.sqlite3-wal'
            os.link(db, wal)
            self.assertEqual(db.stat().st_nlink, 2)
            wal.unlink(); wal.symlink_to(db)
            self.assertTrue(stat.S_ISLNK(wal.lstat().st_mode))
            info = os.statvfs(target)
            self.assertGreaterEqual(info.f_blocks * info.f_frsize, info.f_bavail * info.f_frsize)
            self.assertEqual(sorted(p.name for p in target.iterdir()), [])

    @unittest.skipUnless(sys.platform.startswith('linux'), 'Linux procfs observation only')
    def test_mountinfo_kernel_format(self):
        raw = Path('/proc/self/mountinfo').read_bytes()
        self.assertLessEqual(len(raw), 4 * 1024 * 1024)
        rows = [line.split(b' ') for line in raw.splitlines()]
        self.assertTrue(rows)
        for fields in rows:
            sep = fields.index(b'-')
            self.assertGreaterEqual(sep, 6)
            self.assertEqual(len(fields), sep + 4)
            self.assertTrue(fields[4].startswith(b'/'))
        self.assertTrue(any(fields[4] == b'/' for fields in rows))


if __name__ == '__main__':
    unittest.main(verbosity=2)
