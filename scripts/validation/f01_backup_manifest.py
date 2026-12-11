"""Independent metadata fixture oracle and source boundary checks; does not execute Rust."""
import hashlib
import json
from pathlib import Path
import unittest

ROOT = Path(__file__).resolve().parents[2]
SOURCE = (ROOT / 'crates/persistence/src/backup_manifest.rs').read_text()
MAX_U64 = 2**64 - 1


def unique(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError('duplicate')
        result[key] = value
    return result


def receipt(data):
    return {'bytes': len(data), 'sha256': list(hashlib.sha256(data).digest())}


def oracle(raw):
    if len(raw) > 4096:
        raise ValueError('limit')
    obj = json.loads(raw, object_pairs_hook=unique)
    if type(obj) is not dict or set(obj) != {'version', 'sqlite_schema', 'sqlite_snapshot', 'cas'}:
        raise ValueError('shape')
    if type(obj['version']) is not int or obj['version'] != 1 or type(obj['sqlite_schema']) is not int or obj['sqlite_schema'] != 12:
        raise ValueError('version')
    def size(r):
        if type(r) is not dict or set(r) != {'bytes', 'sha256'}:
            raise ValueError('receipt')
        n, h = r['bytes'], r['sha256']
        if type(n) is not int or not 0 < n <= MAX_U64 or type(h) is not list or len(h) != 32 or any(type(x) is not int or not 0 <= x <= 255 for x in h):
            raise ValueError('receipt value')
        return n
    total = size(obj['sqlite_snapshot'])
    cas = obj['cas']
    if cas != 'verified_empty':
        if type(cas) is not dict or set(cas) != {'included'}:
            raise ValueError('CAS unknown')
        total += size(cas['included'])
    if total > MAX_U64:
        raise ValueError('overflow')
    return total


def fixture():
    return {'version': 1, 'sqlite_schema': 12, 'sqlite_snapshot': receipt(b'synthetic snapshot'),
            'cas': {'included': receipt(b'synthetic CAS')}}


class Contract(unittest.TestCase):
    def test_digest_and_sum(self):
        f = fixture()
        self.assertEqual(bytes(f['sqlite_snapshot']['sha256']).hex(), hashlib.sha256(b'synthetic snapshot').hexdigest())
        self.assertNotEqual(f['sqlite_snapshot'], receipt(b'Synthetic snapshot'))
        self.assertEqual(oracle(json.dumps(f).encode()), 31)
        f['cas'] = 'verified_empty'
        self.assertEqual(oracle(json.dumps(f).encode()), 18)

    def test_reject_unknown_and_excluded_fields(self):
        for key in ('vault', 'wal', 'logs', 'key', 'filename', 'entries'):
            f = fixture(); f[key] = 'SECRET_CANARY'
            with self.assertRaises(ValueError): oracle(json.dumps(f).encode())
        f = fixture(); f['cas'] = 'unknown'
        with self.assertRaises(ValueError): oracle(json.dumps(f).encode())
        f = fixture(); f['sqlite_snapshot']['path'] = '/tmp/secret'
        with self.assertRaises(ValueError): oracle(json.dumps(f).encode())

    def test_reject_sizes_and_versions(self):
        for key, value in [('version', 2), ('sqlite_schema', 9), ('sqlite_schema', 13)]:
            f = fixture(); f[key] = value
            with self.assertRaises(ValueError): oracle(json.dumps(f).encode())
        for n in (0, -1, MAX_U64, MAX_U64 + 1):
            f = fixture(); f['sqlite_snapshot']['bytes'] = n
            with self.assertRaises(ValueError): oracle(json.dumps(f).encode())
        f = fixture(); f['sqlite_snapshot']['sha256'] = [0] * 31
        with self.assertRaises(ValueError): oracle(json.dumps(f).encode())

    def test_reject_ambiguous_encoding(self):
        raw = json.dumps(fixture()).encode()
        for bad in (b'{"version":1,' + raw[1:], raw + b'{}', b' ' * 4097, b'[]'):
            with self.assertRaises(ValueError): oracle(bad)

    def test_no_operational_path(self):
        for forbidden in ('std::fs', 'std::process', 'File::', 'Instance::', 'sqlx::', 'OpenOptions', 'unsafe {'):
            self.assertNotIn(forbidden, SOURCE)
        for guard in ('MAX_BACKUP_MANIFEST_BYTES: usize = 4096', 'crate::storage::SCHEMA', 'CasInventory::Unknown => return Err', 'checked_add(receipt.bytes)', 'Sha256::digest(candidate)', 'deny_unknown_fields'):
            self.assertIn(guard, SOURCE)
        for operation in ('backup', 'restore'):
            self.assertRegex(SOURCE, rf'fn {operation}_authorized\(&self\) -> bool \{{\s*false\s*\}}')
        self.assertNotIn('BackupManifest', (ROOT / 'bins/ai-daemon/src/main.rs').read_text())
        self.assertNotIn('BackupManifest', (ROOT / 'crates/persistence/src/storage.rs').read_text())


if __name__ == '__main__':
    unittest.main(verbosity=2)
