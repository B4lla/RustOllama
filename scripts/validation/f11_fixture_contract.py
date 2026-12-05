"""Independent fingerprint serialization oracle. No DNS, sockets, HTTP or Rust."""
from hashlib import sha256
from ipaddress import IPv4Address
from pathlib import Path
from struct import pack
import sys

ROOT = Path(__file__).resolve().parents[2]
FIXTURE = ROOT / "crates/tool-broker/tests/fixtures/f11/fingerprints.txt"


def main():
    url = b"https://example.com/a?q=hello%20world"
    common = pack(">Q", len(url)) + url
    budget = pack(">BBQQ", 0, 2, 100, 200)
    peer = IPv4Address("93.184.216.34").packed + pack(">H", 443)
    dns = b"f11-dns-v1\0" + common + budget
    get = b"f11-remote-get-v1\0" + common + peer + budget
    actual = [sha256(data).hexdigest() for data in (dns, get)]
    assert FIXTURE.read_text(encoding="ascii").splitlines() == actual
    assert actual[0] != actual[1]
    for variant in (
        get[:-1] + b"\xc9",  # decoded limit 201
        b"f11-remote-get-v1\0" + common + peer + pack(">BBQQ", 1, 2, 100, 200),
        b"f11-remote-get-v1\0" + common + IPv4Address("8.8.8.8").packed + pack(">H", 443) + budget,
        b"f11-remote-get-v1\0" + pack(">Q", len(url) + 1) + url + b"x" + peer + budget,
    ):
        assert sha256(variant).hexdigest() != actual[1]
    print(f"PASS independent DNS/GET SHA-256 fingerprints and four changed-field variants; Python {sys.version.split()[0]}")
    print("No Rust executed; no network, SSRF, DNS rebinding, TLS, broker authorization or WebView validation.")


if __name__ == "__main__":
    main()
