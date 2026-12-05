"""Independent synthetic checks only; no Rust, networking, or hardware."""
from fractions import Fraction


def improvement(base, candidate, minimum_bps):
    return Fraction(base - candidate, base) >= Fraction(minimum_bps, 10_000)


assert min(100, 80) > min(400, 60)  # asymmetric link
assert improvement(1000, 900, 1000)
assert not improvement(1000, 901, 1000)
assert improvement(2**64 - 1, (2**64 - 1) // 2, 1000)
assert Fraction(101, 100) > 1

# Tiny independent credit state model: all operations preserve capacity.
credits = {}
limit, count, chunk = 10, 2, 8
stopped = False
next_ticket = 1


def reserve(size):
    global next_ticket
    if stopped or not 0 < size <= chunk or len(credits) >= count or sum(credits.values()) + size > limit:
        return None
    ticket = next_ticket
    next_ticket += 1
    credits[ticket] = size
    return ticket


def release(ticket, confirmed):
    if not confirmed or ticket not in credits:
        return False
    del credits[ticket]
    return True


a = reserve(8)
assert a == 1 and reserve(3) is None
b = reserve(1)
assert b == 2 and reserve(1) is None
stopped = True
assert reserve(1) is None and not release(a, False)
assert sum(credits.values()) == 9
assert release(a, True) and not release(a, True)
assert release(b, True) and not credits
assert reserve(1) is None
print('PASS: independent F23 synthetic link bottleneck, exact thresholds and credit accounting; no Rust or network')
