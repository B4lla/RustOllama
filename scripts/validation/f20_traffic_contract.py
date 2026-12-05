"""Independent arithmetic for synthetic F20 boundaries, not a Rust test or RPC."""
from fractions import Fraction


def intervals(snapshots):
    result = []
    for (t0, e0, tx0, rx0), (t1, e1, tx1, rx1) in zip(snapshots, snapshots[1:]):
        if t1 <= t0 or e0 != e1 or tx1 < tx0 or rx1 < rx0:
            raise ValueError("non-comparable counters")
        result.append((t1 - t0, tx1 - tx0, rx1 - rx0))
    return result


snapshots = [(1, 1, 100, 10), (1001, 1, 1100, 110), (2001, 1, 1300, 160), (3001, 1, 1330, 180)]
load, prefill, decode = intervals(snapshots)
assert load == (1000, 1000, 100)
assert prefill == (1000, 200, 50)
assert decode == (1000, 30, 20)
assert Fraction(decode[1] + decode[2], 3) == Fraction(50, 3)
for invalid in [(2001, 1, 1330, 180), (3001, 2, 1330, 180), (3001, 1, 0, 180), (3001, 1, 1330, 0)]:
    try:
        intervals(snapshots[:3] + [invalid])
    except ValueError:
        continue
    raise AssertionError("invalid counter accepted")
print("PASS synthetic load/prefill/decode deltas, exact bytes/token, resets, epoch and clock rejection")
print("No Rust executed; not an RPC measurement, placement, cache, quality or security validation.")
