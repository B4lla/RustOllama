"""Independent synthetic oracle for comparison and budget rules; not Rust or hardware."""
from dataclasses import dataclass, replace


@dataclass(frozen=True)
class Trial:
    model: str
    device: str
    effective: str
    workload: str
    cache: str
    quality_policy: str
    passed: bool


def comparable(a, b):
    return (a.device == a.effective and b.device == b.effective
            and a.device != b.device and a.passed and b.passed
            and (a.model, a.workload, a.cache, a.quality_policy)
            == (b.model, b.workload, b.cache, b.quality_policy))


def fits(budget, reserve, margin, peak, active):
    return (not active and peak is not None and peak > 0
            and reserve + margin + peak <= budget)


npu = Trial('synthetic', 'npu', 'npu', 'embedding', 'cold', 'quality-v1', True)
cpu = replace(npu, device='cpu', effective='cpu')
assert comparable(npu, cpu)
assert not comparable(replace(npu, effective='cpu'), cpu)
assert not comparable(npu, replace(cpu, cache='warm'))
assert not comparable(npu, replace(cpu, quality_policy='quality-v2'))
assert not comparable(npu, replace(cpu, passed=False))
assert fits(100, 20, 10, 70, False)
assert not fits(100, 20, 10, 71, False)
assert not fits(100, 20, 10, None, False)
assert not fits(100, 20, 10, 1, True)
assert not fits(100, 101, 0, 1, False)
print('PASS: independent F22 synthetic device identity, comparison and shared-memory arithmetic; no Rust or physical benchmark')
