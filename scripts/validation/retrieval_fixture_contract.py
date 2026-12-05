"""Independent byte/line/hash oracle, not a test of the Rust index."""
from hashlib import sha256
from pathlib import Path
import sys

ROOT = Path(__file__).resolve().parents[2]
FIXTURE = ROOT / "crates/context-engine/tests/fixtures/retrieval.txt"


def main():
    data = FIXTURE.read_bytes()
    assert len(data) == 36
    assert sha256(data).hexdigest() == "971a2566cf50cc245d6424da653e957a8803f17444ee81efffc76bc80e28ecbf"
    lines = data.decode("utf-8").splitlines(keepends=True)
    assert lines == ["alpha\r\n", " café\n", "\n", "needle α\r\n", "needle fin"]
    for first, last, start, end in [(1, 2, 0, 14), (3, 4, 14, 26), (5, 5, 26, 36)]:
        fragment = "".join(lines[first - 1:last])
        assert data[start:end] == fragment.encode("utf-8")
        assert end - start <= 16
        print(f"PASS lines {first}-{last}: bytes [{start},{end}), UTF-8 exact")
    assert b"needle" not in data[:14]
    assert b"needle" in data[14:26] and b"needle" in data[26:]
    assert len(data[14:26]) + len(data[26:]) == 22
    print(f"PASS fixture size, hash, mixed LF/CRLF, Unicode, blank line and final unterminated line (Python {sys.version.split()[0]})")
    print("No Rust code executed; no validation of indexing, permissions, budgets or invalidation.")


if __name__ == "__main__":
    main()
