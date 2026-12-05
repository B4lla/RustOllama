"""Independent arithmetic examples; not Rust execution or model benchmarks."""
from fractions import Fraction

assert Fraction(200, 100) > Fraction(100, 100)
assert Fraction(7, 10) == Fraction(70, 100)
assert not 11 <= 10
assert not 20 < 10
assert 5 < 10
assert Fraction(101, 100) <= 1 + Fraction(100, 10_000)
assert Fraction(102, 100) > 1 + Fraction(100, 10_000)
assert Fraction(900, 1000) <= 1 - Fraction(1000, 10_000)
assert Fraction(901, 1000) > 1 - Fraction(1000, 10_000)
assert (2**64 - 1) + 1 > 2**64 - 1
print('PASS: independent F24 synthetic ratios, KV comparison, latency and elapsed thresholds; no Rust or inference')
