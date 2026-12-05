"""Independent arithmetic oracle, synthetic inputs only; does not execute Rust."""
from fractions import Fraction


def available(budget, os, margin, allocations):
    return budget - os - margin - sum(allocations)


def score(load, prefill, decode, requests):
    return -(-load // requests) + prefill + decode


assert available(100, 20, 10, []) == 70
assert 40 + 40 > available(100, 20, 10, [])  # shared CPU/iGPU pool
assert available(100, 10, 10, [60]) == 20
assert available(100, 10, 10, []) == 80
assert score(21, 10, 20, 2) == 41
assert score(21, 10, 20, 2) >= Fraction(21, 2) + 10 + 20
assert score(20, 10, 20, 2) < score(20, 10, 30, 2)
assert score(20, 10, 10, 2) < score(20, 10, 20, 2)
assert sorted([(40, True, 1), (40, False, 2)])[0][2] == 2
assert 30 < 60  # insufficient reservation for measured peak
print('PASS: independent F21 synthetic budget, shared-pool and ranking arithmetic; no Rust or physical benchmark')
