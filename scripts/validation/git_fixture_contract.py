#!/usr/bin/env python3
"""Independent Git CLI fixture checks; does not execute Rust. No remote or network.
Only creates repositories in a temporary directory. --write explicitly refreshes fixtures.
"""
import argparse
import os
from pathlib import Path
import subprocess
import tempfile

FIXTURES = Path(__file__).resolve().parents[2] / 'crates/git-inspect/tests/fixtures'


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--write', action='store_true')
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix='ai-git-fixtures-') as tmp:
        root = Path(tmp)
        home = root / 'home'
        home.mkdir()
        env = {**os.environ, 'HOME': str(home), 'XDG_CONFIG_HOME': str(home),
               'GIT_CONFIG_NOSYSTEM': '1', 'GIT_CONFIG_GLOBAL': os.devnull,
               'GIT_AUTHOR_NAME': 'Fixture', 'GIT_AUTHOR_EMAIL': 'fixture@example.invalid',
               'GIT_COMMITTER_NAME': 'Fixture', 'GIT_COMMITTER_EMAIL': 'fixture@example.invalid',
               'GIT_AUTHOR_DATE': '2020-01-01T00:00:00Z', 'GIT_COMMITTER_DATE': '2020-01-01T00:00:00Z',
               'GIT_TERMINAL_PROMPT': '0', 'LC_ALL': 'C'}
        # Never inherit caller Git repository, config or alternate object state.
        for key in list(env):
            if key.startswith('GIT_') and key not in {
                'GIT_CONFIG_NOSYSTEM', 'GIT_CONFIG_GLOBAL', 'GIT_AUTHOR_NAME', 'GIT_AUTHOR_EMAIL',
                'GIT_COMMITTER_NAME', 'GIT_COMMITTER_EMAIL', 'GIT_AUTHOR_DATE', 'GIT_COMMITTER_DATE',
                'GIT_TERMINAL_PROMPT'}:
                del env[key]
        repo = root / 'repo'
        repo.mkdir()

        def git(*argv, expected=0):
            p = subprocess.run(['git', '-c', 'core.hooksPath=' + str(home),
                                '-c', 'core.autocrlf=false', '-c', 'commit.gpgsign=false', *argv],
                               cwd=repo, env=env, capture_output=True, timeout=20)
            if p.returncode != expected:
                raise RuntimeError(f'{argv}: {p.returncode}: {p.stderr!r}')
            return p.stdout

        def put(name, data):
            (repo / name).write_bytes(data)

        def status():
            return git('--no-optional-locks', 'status', '--porcelain=v2', '--branch', '-z', '--untracked-files=all')

        def diff(*refs, fmt='--name-status'):
            return git('diff', '--no-ext-diff', '--no-textconv', '--find-renames', fmt, '-z', *refs, '--')

        captures = {}
        print(git('--version').decode().strip())
        git('init', '--object-format=sha1', '-b', 'base')
        captures['unborn.status'] = status()
        assert captures['unborn.status'] == b'# branch.oid (initial)\0# branch.head base\0'
        for name, data in {'old name.txt': b'rename content\n' * 8, 'both.txt': b'base\n',
                           'binary.dat': b'\x00\x01', 'conflict.txt': b'base\n', 'gone.txt': b'gone\n'}.items():
            put(name, data)
        git('add', '--all')
        git('commit', '-m', 'base')
        base = git('rev-parse', 'HEAD').strip()
        git('switch', '-c', 'feature')
        git('branch', '--set-upstream-to=base')
        put('feature.txt', b'feature\n')
        put('conflict.txt', b'feature\n')
        git('add', '--all')
        git('commit', '-m', 'feature')
        git('switch', 'base')
        put('base.txt', b'base branch\n')
        put('conflict.txt', b'other\n')
        git('add', '--all')
        git('commit', '-m', 'base divergence')
        git('switch', 'feature')
        ancestor = git('merge-base', 'HEAD', 'base').strip()
        assert ancestor == base
        captures['branch.changes'] = diff(ancestor.decode(), 'HEAD')
        assert b'A\0feature.txt\0' in captures['branch.changes'] and b'base.txt' not in captures['branch.changes']
        git('mv', 'old name.txt', 'new name.txt')
        put('both.txt', b'staged\n')
        git('add', 'both.txt')
        put('both.txt', b'unstaged\n')
        put('binary.dat', b'\x00\x02')
        (repo / 'gone.txt').unlink()
        put('untracked space.txt', b'new\n')
        # Windows does not permit these filenames; fixed portable captures are
        # supplemented by separate synthetic byte-path unit tests.
        captures['dirty.status'] = status()
        captures['staged.changes'] = diff('--cached')
        captures['working.changes'] = diff()
        captures['working.numstat'] = diff(fmt='--numstat')
        captures['staged.numstat'] = diff('--cached', fmt='--numstat')
        dirty = captures['dirty.status']
        assert b'# branch.ab +1 -1\0' in dirty
        assert b'2 R. ' in dirty and b' new name.txt\0old name.txt\0' in dirty
        assert b'1 MM ' in dirty and b'? untracked space.txt\0' in dirty
        assert b'R100\0old name.txt\0new name.txt\0' in captures['staged.changes']
        assert b'-\t-\tbinary.dat\0' in captures['working.numstat']
        assert b'0\t0\t\0old name.txt\0new name.txt\0' in captures['staged.numstat']
        # Discard only the temporary fixture's modifications; no user repo is touched.
        git('reset', '--hard', 'HEAD')
        (repo / 'untracked space.txt').unlink()
        git('merge', '--no-edit', 'base', expected=1)
        captures['conflict.status'] = status()
        assert b'u UU ' in captures['conflict.status'] and b' conflict.txt\0' in captures['conflict.status']
        git('merge', '--abort')
        git('switch', '--detach', 'HEAD')
        captures['detached.status'] = status()
        assert b'# branch.head (detached)\0' in captures['detached.status']
        assert not git('remote')
        if args.write:
            FIXTURES.mkdir(parents=True, exist_ok=True)
            for name, data in captures.items():
                (FIXTURES / name).write_bytes(data)
        for name, data in sorted(captures.items()):
            assert (FIXTURES / name).read_bytes() == data, f'fixture differs: {name}'
            print(f'PASS {name}: {len(data)} bytes (actual Git, not Rust parser)')
        print('PASS: divergent local branches, dirty tree, rename, binary, conflict, detached/unborn; no remote')


if __name__ == '__main__':
    main()
