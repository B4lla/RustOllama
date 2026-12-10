"""Exercise the campaign using the OpenSSH fixture's trusted local CPU worker."""
from contextlib import suppress
import json
from pathlib import Path
import shutil
import socket
import subprocess
import sys
import time

from f20_real_two_process_fixture import artifact, prepare_case, private_file
from f23_route_campaign import digest


def verify_campaign(root, args, peer, real_iperf, ip_tool=None):
    if ip_tool is None:
        ip_tool = shutil.which("ip")
    if ip_tool is None:
        raise RuntimeError("iproute2 is required for the route campaign")
    ip_tool = Path(ip_tool).resolve(strict=True)
    iperf = real_iperf.resolve(strict=True)
    version = subprocess.check_output([iperf, "--version"], text=True).splitlines()[0].split()[1]
    # Avoid ephemeral collisions with the SSH listener and its worker
    # (whose port is intentionally still free before each managed run).
    reserved = []
    try:
        while True:
            sock = socket.create_server(("127.0.0.1", 0))
            reserved.append(sock)
            port = sock.getsockname()[1]
            if port not in (peer["ssh_port"], peer["worker_port"]):
                break
    finally:
        for sock in reserved:
            sock.close()
    with subprocess.Popen([iperf, "-s", "-B", "127.0.0.1", "-p", str(port)],
                          stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL) as service:
        try:
            until = time.monotonic() + 4
            while service.poll() is None and time.monotonic() < until:
                try:
                    with socket.create_connection(("127.0.0.1", port), timeout=.2):
                        break
                except OSError:
                    time.sleep(.05)
            else:
                raise RuntimeError("disposable iperf3 listener did not start")
            runtime, _ = prepare_case(root, args, blocker=False, ssh=peer)
            prompt = root / "synthetic_prompt.txt"
            private_file(prompt, "ab")
            review = root / "route_campaign.json"
            private_file(review, json.dumps({
                "schema": 1, "label": "cpu-loopback", "scope": "loopback_fixture",
                "source": "127.0.0.1", "peer": "127.0.0.1", "interface": "lo",
                "iperf_port": port, "iperf_version": version, "seconds": 2, "rounds": 2,
                "profiles": ["baseline", "low_latency"], "ip": artifact(ip_tool),
                "iperf3": artifact(iperf), "runner": artifact(args.runner),
                "coordinator": artifact(runtime), "prompt": artifact(prompt),
            }))
            review_sha = digest(review.read_bytes())
            driver = Path(__file__).with_name("f23_route_campaign.py")
            result = subprocess.run([sys.executable, driver, "--review", review, "--sha256", review_sha,
                                     "--confirm-isolated-lab"], capture_output=True, timeout=100, check=False)
            if result.returncode:
                raise RuntimeError(f"route campaign failed: {result.stderr.decode(errors='replace')}")
            report = json.loads(result.stdout)
            if (report["scope"] != "loopback_fixture" or report["auto_selected_profile"] is not None
                or report["exact_text_and_token_parity"] is not True or report["completion_tokens"] != 4
                or len(report["iperf"]["samples"]) != 4
                or any(val <= 0 for val in report["iperf"]["receiver_median_bits_per_second"].values())
                or set(report["rpc"]["samples"]) != {"baseline", "low_latency"}
                or any(len(rows) != 2 for rows in report["rpc"]["samples"].values())
                or any(key in result.stdout for key in (b"127.0.0.1", b"private_dir", b"identity", b"aaaa"))):
                raise RuntimeError("invalid or unredacted campaign report")
            for direction, value in report["iperf"]["receiver_median_bits_per_second"].items():
                print(f"campaign loopback {direction} median receiver Mbit/s={value / 1e6:.2f}")
            print(f"PASS: loopback campaign iproute2={ip_tool.name} iperf3={version}, "
                  "forward/reverse plus paired native RPC with unchanged text and no auto-selection")
        finally:
            if service.poll() is None:
                with suppress(ProcessLookupError):
                    service.terminate()
                try:
                    service.wait(timeout=3)
                except subprocess.TimeoutExpired:
                    service.kill()
                    service.wait(timeout=2)
    with socket.socket() as test:
        test.settimeout(.5)
        if test.connect_ex(("127.0.0.1", port)) == 0:
            raise RuntimeError("fixture iperf3 server kept listening")
