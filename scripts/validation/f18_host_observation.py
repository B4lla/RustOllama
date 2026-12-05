"""Independent Linux observation, not an execution of Rust or a hardware benchmark."""
from pathlib import Path
import sys


def main():
    if sys.platform != "linux":
        print("SKIP: Linux-only observation")
        return
    fields = {}
    for line in Path('/proc/meminfo').read_text().splitlines():
        key, sep, value = line.partition(':')
        if sep and key in ('MemTotal', 'MemAvailable'):
            count, unit = value.split()
            assert unit == 'kB' and key not in fields
            fields[key] = int(count) * 1024
    assert 0 <= fields['MemAvailable'] <= fields['MemTotal']
    print('PASS kernel-visible memory units and bounds; not installed or reservable RAM')
    root = Path('/sys/fs/cgroup')
    membership = Path('/proc/self/cgroup').read_text()
    mounts = Path('/proc/self/mountinfo').read_text()
    canonical = [line for line in mounts.splitlines()
                 if line.split(' - ')[0].split()[4] == str(root)]
    groups = [line[3:] for line in membership.splitlines() if line.startswith('0::')]
    if (len(canonical) != 1 or canonical[0].split()[3] != '/' or
        canonical[0].split(' - ')[1].split()[0] != 'cgroup2' or len(groups) != 1):
        print('SKIP: unsupported mount layout')
        return
    relative = groups[0]
    if not relative.startswith('/') or any(p in ('.', '..') for p in relative.split('/')) or '\\' in relative:
        print('SKIP: unsupported cgroup path')
        return
    group = root / relative.lstrip('/')
    limits, headrooms = [], []
    for ancestor in (group, *group.parents):
        if not ancestor.is_relative_to(root):
            break
        try:
            cap = (ancestor / 'memory.max').read_text().strip()
            current = int((ancestor / 'memory.current').read_text())
        except OSError:
            print('SKIP: visible ancestor lacks memory files')
            return
        assert current >= 0
        if cap != 'max':
            amount = int(cap)
            assert amount >= 0
            limits.append(amount)
            headrooms.append(max(0, amount - current))
    if (Path('/proc/self/cgroup').read_text() != membership or
        Path('/proc/self/mountinfo').read_text() != mounts):
        print('SKIP: membership or mount changed')
        return
    if limits:
        assert 0 <= min(headrooms) <= min(limits)
        print('PASS finite visible cgroup limit and headroom arithmetic')
    else:
        print('PASS visible limits unlimited; headroom unknown')
    print('No Rust, physical target hardware, hidden ancestors, allocation or runtime validated.')


if __name__ == '__main__':
    main()
