"""Exercise Arc review and generation gates with a test double, and a CPU-only
llama-server. No physical or software Vulkan backend is claimed in this test."""
import argparse
import hashlib
import json
from pathlib import Path
import socket
import struct
import subprocess
import sys
import tempfile
import time

from f20_real_two_process_fixture import COMMIT, synthetic_model


def artifact(path):
    path = path.resolve(strict=True)
    with path.open("rb") as file:
        return {"path": str(path), "sha256": hashlib.file_digest(file, "sha256").hexdigest()}


def arc_graph(path):
    # Synthetic shape and exact arithmetic, not an observed device or PCI ID.
    lines = [f"AGP1\t{COMMIT}\tVULKAN\tGRAPH",
             "D\tVULKAN\tIGPU\t56756c6b616e30\t" + b"Fixture Arc (not hardware)".hex()
             + "\t" + b"0000:00:02.0".hex() + "\t-\t-",
             "G\t5\t4096"]
    for t in range(6):
        fields = ["T", str(t), "1", str(100 + t), "2"]
        for n in range(4):
            for m in range(8):
                out = sum(((m * 3 + k + t) % 11 - 5) * ((n * 7 + k * 2 + t * 3) % 13 - 6)
                          for k in range(64))
                fields.append(struct.pack(">f", out).hex())
        lines.append("\t".join(fields))
    path.write_text("\n".join(lines + ["END", ""]), encoding="ascii")


def invoke(root, args, helper, runtime_id="0000:00:02.0", vendor="8086", age=0, repetitions=1):
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    pci = root / "pci.json"
    pci.write_text(json.dumps({
        "schema": 1, "observed_at": int(time.time()) - age, "bdf": runtime_id,
        "hardware_id": f"PCI\\VEN_{vendor}&DEV_1234", "driver_version": "32.0.101.6557",
    }), encoding="utf-8")
    pci.chmod(0o600)
    manifest = root / "arc.json"
    manifest.write_text(json.dumps({
        "source_commit": COMMIT, "llama_server": artifact(helper),
        "model": artifact(root / "model.gguf"), "arc_graph": artifact(root / "graph.agp1"),
        "arc_helper": artifact(root / "fixture-server"), "pci_review": artifact(pci),
        "device": "Vulkan0", "runtime_id": runtime_id, "private_dir": str(root),
        "port": port, "context": 256, "max_output": 4, "threads": 2,
        "startup_seconds": 10, "generation_seconds": 10, "repetitions": repetitions,
    }), encoding="utf-8")
    manifest.chmod(0o600)
    result = subprocess.run(
        [args.runner, "arc-compare", manifest, "--confirm-isolated-lab"],
        input=b"ab", capture_output=True, timeout=60, check=False,
    )
    with socket.socket() as sock:
        sock.settimeout(1)
        if sock.connect_ex(("127.0.0.1", port)) == 0:
            raise RuntimeError("local server survived cleanup")
    if list(root.glob("llama-probe-key-*")):
        raise RuntimeError("ephemeral key remains after run")
    return result


def require(condition, result):
    if not condition:
        raise RuntimeError(f"Arc contract mismatch: {result.stderr.decode('utf-8', 'replace')}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--runner", type=Path, required=True)
    parser.add_argument("--cpu-server", type=Path, required=True)
    parser.add_argument("--work-dir", type=Path, required=True)
    args = parser.parse_args()
    args.runner = args.runner.resolve(strict=True)
    with tempfile.TemporaryDirectory(dir=args.work_dir.resolve(strict=True)) as scratch:
        root = Path(scratch)
        fake = root / "fixture-server"
        py = Path(sys.executable).resolve(strict=True)
        if " " in str(py):
            raise SystemExit("use a Python interpreter path without spaces")
        fake.write_text(
            f"#!{py}\n" + Path(__file__).with_name("f22_arc_http_fixture.py").read_text(),
            encoding="utf-8",
        )
        fake.chmod(0o700)
        synthetic_model(root / "model.gguf")
        arc_graph(root / "graph.agp1")
        mode = root / "fixture-mode"
        received = root / "received"

        mode.write_text("equal")
        result = invoke(root, args, fake, repetitions=3)
        require(result.returncode == 0 and b'"same_text":true' in result.stderr, result)
        require(received.read_text() == "CPU\nVulkan0\nVulkan0\nCPU\nCPU\nVulkan0\n", result)
        report = json.loads(result.stderr.splitlines()[-1])
        require([pair["order"] for pair in report["trials"]] ==
                ["cpu_then_vulkan", "vulkan_then_cpu", "cpu_then_vulkan"], result)
        require(report["cpu_median"]["decode_tokens_per_second"] == 500.0
                and report["vulkan_median"]["prefill_ms"] == 8.0, result)
        chunks = [json.loads(row) for row in result.stdout.splitlines()]
        require(any(row.get("content") == "aaa" for row in chunks), result)

        received.unlink()
        mode.write_text("wrong-output")
        result = invoke(root, args, fake)
        require(result.returncode != 0 and not result.stdout, result)
        require(received.read_text() == "CPU\n", result)

        received.unlink()
        mode.write_text("different")
        result = invoke(root, args, fake)
        require(result.returncode != 0 and not result.stdout and b'"same_text":false' in result.stderr,
                result)
        require(received.read_text() == "CPU\nVulkan0\n", result)

        received.unlink()
        mode.write_text("empty")
        result = invoke(root, args, fake)
        require(result.returncode != 0 and not result.stdout and b"requires visible generated text" in result.stderr,
                result)
        require(received.read_text() == "CPU\nVulkan0\n", result)

        for scenario, reason in [
            ("different-work", b"benchmark token counts differ"),
            ("cached", b"native prefill/decode timings"),
            ("missing-timings", b"invalid or unsupported chat stream"),
        ]:
            received.unlink()
            mode.write_text(scenario)
            result = invoke(root, args, fake)
            require(result.returncode != 0 and not result.stdout and reason in result.stderr, result)
            require(received.read_text() == "CPU\nVulkan0\n", result)

        received.unlink()
        result = invoke(root, args, fake, runtime_id="0000:00:03.0")
        require(result.returncode != 0 and not result.stdout and not received.exists(), result)
        require(b"does not match the reviewed Vulkan identity" in result.stderr, result)

        for scenario, reason in [
            ("live-bdf-changed", b"live Arc inventory no longer matches"),
            ("ambiguous", b"unexpected or ambiguous llama-server device inventory"),
        ]:
            mode.write_text(scenario)
            result = invoke(root, args, fake)
            require(result.returncode != 0 and not result.stdout and not received.exists(), result)
            require(reason in result.stderr, result)
        mode.write_text("equal")
        for kwargs, reason in [
            ({"vendor": "10DE"}, b"does not match the reviewed Intel adapter"),
            ({"age": 601}, b"PCI review is stale"),
        ]:
            result = invoke(root, args, fake, **kwargs)
            require(result.returncode != 0 and not result.stdout and not received.exists(), result)
            require(reason in result.stderr, result)

        mode.write_text("switch-after-cpu")
        result = invoke(root, args, fake)
        require(result.returncode != 0 and not result.stdout, result)
        require(received.read_text() == "CPU\n", result)
        require(b"Vulkan alias or description changed" in result.stderr, result)
        received.unlink()

        # Native upstream --list-devices really reports no Vulkan for this CPU build.
        mode.write_text("equal")
        result = invoke(root, args, args.cpu_server)
        require(result.returncode != 0 and not result.stdout, result)
        require(b"llama-server did not enumerate the reviewed Vulkan adapter" in result.stderr, result)

        # The controlled wrapper supplies synthetic inventory only. All native
        # requests are forwarded to real CPU llama.cpp, which must complete the
        # reference then refuse the actual attempt to select Vulkan.
        wrapper = root / "cpu-with-test-inventory"
        wrapper.write_text(
            f"#!{py}\nimport os, sys\n"
            f"chosen = {str(fake)!r} if sys.argv[1:] == ['--list-devices'] else {str(args.cpu_server.resolve(strict=True))!r}\n"
            "os.execv(chosen, [chosen] + sys.argv[1:])\n",
            encoding="utf-8",
        )
        wrapper.chmod(0o700)
        result = invoke(root, args, wrapper)
        require(result.returncode != 0 and not result.stdout, result)
        require(b'"backend_requested":"cpu"' in result.stderr and b'"status":"stream_complete"' in result.stderr,
                result)
        phases = [json.loads(row) for row in result.stderr.splitlines() if row.startswith(b"{")]
        require(any(row.get("measurement") == "pinned_llama_cpp_reported_phases"
                    and row.get("backend_requested") == "cpu"
                    and row["prefill_ms"] > 0 and row["decode_ms"] > 0 for row in phases), result)
        require(b'"same_text":' not in result.stderr, result)
    print("PASS: mock Arc contract; real CPU reference, unavailable Vulkan blocked")


if __name__ == "__main__":
    main()
