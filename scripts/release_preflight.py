#!/usr/bin/env python3
"""Read-only F25 source preflight, not a release authorizer or secret scanner.
Run in a trusted, private checkout. Python is development tooling only.
"""
import argparse
import hashlib
import json
from pathlib import Path, PurePosixPath
import re
import subprocess
import sys

PLAN_HASH = 'fc68176770302766d334803be4034fb21c0cb365842c76a89cff6e69bdf687f0'
OPTIONAL = {'F23', 'F23a', 'F24', 'F11c'}
CONDITIONAL = {'F13a', 'F14a', 'F15c'}
CROSS = {'BUILD', 'DEPENDENCIES', 'IDENTITY', 'EXECUTION', 'RECOVERY',
         'PERFORMANCE', 'EVALS', 'HARDWARE', 'INTERACTION', 'RELEASE', 'PRIVACY', 'REVIEW'}


def digest(path):
    h = hashlib.sha256()
    with path.open('rb') as stream:
        for chunk in iter(lambda: stream.read(65536), b''):
            h.update(chunk)
    return h.hexdigest()


def safe_file(root, name):
    # This is not a boundary against concurrent hostile writers.
    p = PurePosixPath(name)
    if (not name or p.is_absolute() or p.as_posix() != name or '\\' in name
            or ':' in name or any(ord(c) < 32 for c in name)
            or any(part.casefold() in ('..', '.', '.git') for part in p.parts)):
        raise ValueError('unsafe path')
    current = root
    for part in p.parts:
        current = current / part
        if current.is_symlink() or getattr(current.lstat(), 'st_file_attributes', 0) & 0x400:
            raise ValueError('link or reparse point')
    if not current.is_file():
        raise ValueError('not a regular file')
    return current


def manifest_entries(content):
    result = {}
    folded = set()
    for line in content.splitlines():
        m = re.fullmatch(r'([0-9a-f]{64})  (.+)', line)
        if not m or m[2] == 'SHA256SUMS' or m[2].casefold() in folded:
            raise ValueError('invalid or duplicate manifest entry')
        result[m[2]] = m[1]
        folded.add(m[2].casefold())
    if not result:
        raise ValueError('empty manifest')
    return result


def git(root, *args):
    return subprocess.check_output(['git', '-C', str(root), *args],
                                   stderr=subprocess.DEVNULL, timeout=30)


def tracked_paths(raw):
    result = set()
    for entry in raw.split(b'\0'):
        if not entry:
            continue
        meta, name = entry.split(b'\t', 1)
        mode, _, stage = meta.split()
        path = name.decode('utf-8', errors='strict')
        if mode not in (b'100644', b'100755') or stage != b'0' or path in result:
            raise ValueError('unsupported index entry')
        result.add(path)
    return result


def verify_manifest(root, tracked):
    entries = manifest_entries(safe_file(root, 'SHA256SUMS').read_text(encoding='utf-8'))
    if 'SHA256SUMS' not in tracked or set(entries) != tracked - {'SHA256SUMS'}:
        raise ValueError('manifest coverage mismatch')
    if any(digest(safe_file(root, name)) != sha for name, sha in entries.items()):
        raise ValueError('manifest hash mismatch')
    return len(entries)


def plan_ids(plan):
    return set(re.findall(r'^### (F\d\d) — ', plan, re.M)) | set(
        re.findall(r'^\| (F\d\d[a-z])(?: — [^|]+)? \|', plan, re.M))


def unique_object(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError('duplicate JSON key')
        result[key] = value
    return result


def validate_matrix(matrix, expected):
    if not isinstance(matrix, dict):
        raise ValueError('invalid matrix')
    if matrix.get('schema') != 1 or matrix.get('version') != '0.0.29':
        raise ValueError('unsupported gate schema or version')
    gates = matrix['gates']
    if not isinstance(gates, list):
        raise ValueError('invalid gates')
    seen = set()
    for gate in gates:
        if not isinstance(gate, dict) or not isinstance(gate.get('id'), str):
            raise ValueError('invalid gate')
        ident = gate['id']
        scope = ('optional' if ident in OPTIONAL else 'provider_conditional' if ident in CONDITIONAL
                 else 'required_review')
        if (ident in seen or ident not in expected or gate['scope'] != scope
                or gate['state'] not in ('open', 'partial')
                or not all(isinstance(gate[k], str) and gate[k].strip() for k in ('title','source','review'))):
            raise ValueError('invalid, duplicate or unverified gate')
        seen.add(ident)
    if seen != expected:
        raise ValueError('incomplete gate matrix')
    return gates


def preflight(root):
    report = {'schema': 1, 'release_ready': False, 'classification': 'development_only',
              'checks': {}, 'blockers': [], 'open_gates': [], 'optional_gates': [],
              'provider_review_gates': []}
    checks = report['checks']
    try:
        root = root.resolve(strict=True)
        if Path(git(root, 'rev-parse', '--show-toplevel').decode().strip()).resolve() != root:
            raise ValueError('root mismatch')
        tracked = tracked_paths(git(root, 'ls-files', '--stage', '-z'))
        checks['git_clean'] = not bool(git(root, 'status', '--porcelain=v1', '-z', '--untracked-files=all'))
        checks['manifest_entries'] = verify_manifest(root, tracked)
        checks['manifest_integrity'] = True
        checks['lockfile_tracked'] = 'Cargo.lock' in tracked
        if checks['lockfile_tracked']:
            safe_file(root, 'Cargo.lock')
        plan_path = safe_file(root, 'PLAN.md')
        checks['original_plan'] = digest(plan_path) == PLAN_HASH
        if not checks['original_plan']:
            raise ValueError('plan differs from F24 baseline')
        matrix = json.loads(safe_file(root, 'docs/security/release-gates.json').read_text(encoding='utf-8'),
                            object_pairs_hook=unique_object)
        gates = validate_matrix(matrix, plan_ids(plan_path.read_text(encoding='utf-8')) | CROSS)
        for gate in gates:
            safe_file(root, gate['source'])
            safe_file(root, gate['review'])
            key = {'optional':'optional_gates','provider_conditional':'provider_review_gates',
                   'required_review':'open_gates'}[gate['scope']]
            report[key].append(gate['id'])
        checks['gate_inventory_complete'] = True
        if not checks['git_clean']:
            report['blockers'].append('dirty_checkout')
        if not checks['lockfile_tracked']:
            report['blockers'].append('missing_tracked_lockfile')
    except (OSError, ValueError, KeyError, TypeError, subprocess.SubprocessError):
        report['blockers'].append('preflight_invalid_or_unavailable')
    # No evidence intake or approval authority has been implemented. Never accept
    # a stable release via editing JSON or providing a synthetic pass receipt.
    report['blockers'].append('release_acceptance_not_established')
    return report


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--root', type=Path, default=Path(__file__).resolve().parents[1])
    args = parser.parse_args()
    report = preflight(args.root)
    print(json.dumps(report, indent=2, sort_keys=True))
    return 2 if 'preflight_invalid_or_unavailable' in report['blockers'] else 1


if __name__ == '__main__':
    sys.exit(main())
