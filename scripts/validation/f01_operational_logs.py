"""Independent format/source checks and Linux filesystem observations; does not execute Rust."""
import json
import os
import re
import stat
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
SOURCE = (ROOT / 'bins/ai-daemon/src/operational_log.rs').read_text()
DAEMON = (ROOT / 'bins/ai-daemon/src/diagnostic.rs').read_text()


class Contract(unittest.TestCase):
    def test_wire_shape_and_fixed_events(self):
        pattern = r'Self::(\w+) => \("(\w+)", "(\w+)"\)'
        events = re.findall(pattern, SOURCE)
        self.assertEqual(len(events), 7)
        self.assertEqual({code for _, _, code in events}, {
            'starting', 'ready', 'idle', 'stopped', 'failed', 'peer_rejected', 'session_rejected'})
        literal = re.search(r'Ok\(format!\(\s*("(?:\\.|[^"\\])*")\s*\)\)', SOURCE)
        self.assertIsNotNone(literal)
        template = json.loads(literal.group(1))
        for _, level, code in events:
            record = template.format(timestamp_ms=2**64 - 1, level=level, code=code)
            self.assertTrue(record.endswith('\n'))
            self.assertLess(len(record.encode()), 128)
            self.assertEqual(json.loads(record), {'v': 1, 'timestamp_ms': 2**64-1, 'level': level, 'event': code})

    def test_bounds_and_retention_are_explicit(self):
        self.assertIn('MAX_BYTES: u64 = 256 * 1024', SOURCE)
        self.assertIn('Duration::from_secs(30 * 24 * 60 * 60)', SOURCE)
        self.assertIn('NAMES: [&str; 3]', SOURCE)
        self.assertIn('meta.len().saturating_add(size) > MAX_BYTES', SOURCE)
        self.assertRegex(SOURCE, r'now\s*\.duration_since\(meta\.modified\(\)\?\)\s*\.is_ok_and')
        self.assertIn('day(now)? > day(meta.modified()?)?', SOURCE)

    def test_sink_does_not_take_payload(self):
        self.assertIn('fn record(&mut self, event: Event)', SOURCE)
        self.assertIn('fn record(self, now: SystemTime)', SOURCE)
        self.assertNotIn('serde_json::Value', SOURCE)
        calls = re.findall(r'log\.record\(([^)]+)\)', DAEMON.split('#[cfg(test)]')[0])
        self.assertTrue(calls)
        self.assertTrue(all(re.fullmatch(r'Event::\w+|stop|event', call) for call in calls))
        self.assertIn('let db = Instance::open(&dir).await?;\n    let mut log', DAEMON)
        self.assertIn('Duration::from_secs(60)', DAEMON.split('fn record_rejection')[1].split('pub async fn serve')[0])

    @unittest.skipUnless(os.name == 'posix', 'POSIX filesystem fixture only')
    def test_kernel_distinguishes_links_and_private_files(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            target = root / 'file'
            fd = os.open(target, os.O_CREAT | os.O_EXCL | os.O_WRONLY, 0o600)
            os.close(fd)
            self.assertEqual(stat.S_IMODE(target.stat().st_mode), 0o600)
            alias = root / 'alias'
            os.link(target, alias)
            self.assertEqual(target.stat().st_nlink, 2)
            alias.unlink()
            alias.symlink_to(target)
            self.assertTrue(stat.S_ISLNK(alias.lstat().st_mode))
            self.assertEqual(target.stat().st_nlink, 1)


if __name__ == '__main__':
    unittest.main(verbosity=2)
