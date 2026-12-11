"""Run real pinned llama.cpp on one Unix host with a synthetic GGUF.

This checks the Rust coordinator, real native worker and real RPC data; the
transport fixture does not test SSH authentication or a physical network.
Requires NumPy and the pinned checkout's gguf-py on PYTHONPATH. No downloads.
"""
import argparse
import hashlib
import json
from pathlib import Path
import socket
import resource
import statistics
import subprocess
import sys
import tempfile
import time

import numpy as np
from gguf import GGUFWriter

COMMIT = "1579b02545274244eb159d204218d8dfab37baf0"


def synthetic_model(path):
    alphabet = list(range(33, 127)) + list(range(161, 173)) + list(range(174, 256))
    letters = list(alphabet)
    original = set(alphabet)
    for value in range(256):
        if value not in original:
            letters.append(256 + len(alphabet) - len(original))
            alphabet.append(value)
    encoding = dict(zip(alphabet, map(chr, letters), strict=True))
    tokens = ["<|bos|>", "<|eos|>"] + [encoding[i] for i in range(256)] + ["ab"]

    writer = GGUFWriter(path, "llama")
    writer.add_name("Synthetic F20 two-process fixture")
    writer.add_file_type(0)
    writer.add_context_length(256)
    writer.add_embedding_length(32)
    writer.add_block_count(2)
    writer.add_feed_forward_length(64)
    writer.add_head_count(4)
    writer.add_head_count_kv(4)
    writer.add_rope_dimension_count(8)
    writer.add_layer_norm_rms_eps(1e-5)
    writer.add_tokenizer_model("gpt2")
    writer.add_tokenizer_pre("gpt-2")
    writer.add_token_list(tokens)
    writer.add_token_types([3, 3] + [1] * (len(tokens) - 2))
    writer.add_token_merges(["a b"])
    writer.add_bos_token_id(0)
    writer.add_eos_token_id(1)
    writer.add_add_bos_token(False)

    writer.add_tensor("token_embd.weight", np.ones((len(tokens), 32), dtype=np.float32))
    writer.add_tensor("output_norm.weight", np.ones(32, dtype=np.float32))
    output = np.zeros((len(tokens), 32), dtype=np.float32)
    output[tokens.index("a")] = 1
    writer.add_tensor("output.weight", output)
    rng = np.random.default_rng(42)
    for layer in range(2):
        for norm in ("attn_norm", "ffn_norm"):
            writer.add_tensor(f"blk.{layer}.{norm}.weight", np.ones(32, dtype=np.float32))
        for name, shape in (
            ("attn_q", (32, 32)), ("attn_k", (32, 32)), ("attn_v", (32, 32)),
            ("attn_output", (32, 32)), ("ffn_gate", (64, 32)), ("ffn_up", (64, 32)),
            ("ffn_down", (32, 64)),
        ):
            writer.add_tensor(f"blk.{layer}.{name}.weight",
                              rng.standard_normal(shape, dtype=np.float32) * np.float32(.05))
    writer.write_header_to_file()
    writer.write_kv_data_to_file()
    writer.write_tensors_to_file(progress=False)
    writer.close()


def artifact(path):
    path = path.resolve(strict=True)
    with path.open("rb") as file:
        sha256 = hashlib.file_digest(file, "sha256").hexdigest()
    return {"path": str(path), "sha256": sha256}


def private_file(path, contents):
    path.write_text(contents, encoding="utf-8")
    path.chmod(0o600)


def free_ports(count=3):
    sockets = [socket.socket() for _ in range(count)]
    try:
        for sock in sockets:
            sock.bind(("127.0.0.1", 0))
        return [sock.getsockname()[1] for sock in sockets]
    finally:
        for sock in sockets:
            sock.close()


def prepare_case(root, args, blocker, profile="baseline", measured=False, ssh=None, max_output=4,
                 worker_executable=None, generation_idle_seconds=None):
    if ssh is None:
        server, forward, worker = free_ports()
    else:
        worker = ssh["worker_port"]
        server, forward = free_ports(2)
        while worker in (server, forward) or ssh["ssh_port"] in (server, forward):
            server, forward = free_ports(2)
    ports = [server, forward, worker]
    native = args.native_bin
    worker_config, coordinator_config = root / "worker.json", root / "coordinator.json"
    private_file(worker_config, json.dumps({
        "source_commit": COMMIT, "rpc_server": artifact(worker_executable or (native / "ggml-rpc-server")),
        "private_dir": str(root), "worker_port": worker, "device": "CPU", "threads": 2,
        "startup_seconds": 15, "lifetime_seconds": 90,
    }))
    transport = ({
        "client": artifact(root / "fixture-transport"),
        "known_hosts": str(root / "known-hosts-fixture"), "identity": str(root / "identity-fixture"),
        "host": "192.168.10.20", "user": "fixture", "ssh_port": 22,
    } if ssh is None else dict(ssh))
    transport.update({
        "forward_port": forward, "worker_port": worker,
        "managed_worker": {"launcher": str(args.runner.resolve(strict=True)), "manifest": str(worker_config)},
    })
    private_file(coordinator_config, json.dumps({
        "source_commit": COMMIT, "llama_server": artifact(native / "llama-server"),
        "model": artifact(root / "synthetic.gguf"), "private_dir": str(root),
        "server_port": server, "local_device": "CPU", "repeating_layers": 3 if blocker else 2,
        "relay_profile": profile, "measure_native_phases": measured,
        "local_layers": 2 if blocker else 1, "context": 256, "max_output": max_output,
        "threads": 2, "startup_seconds": 25, "generation_seconds": 15,
        "generation_idle_seconds": generation_idle_seconds, "ssh": transport,
    }))
    return coordinator_config, ports


def confirm_ports_closed(ports, wait_seconds=0):
    until = time.monotonic() + wait_seconds
    for number in ports:
        while True:
            with socket.socket() as verify:
                verify.settimeout(.5)
                if verify.connect_ex(("127.0.0.1", number)) != 0:
                    break
            if time.monotonic() >= until:
                raise RuntimeError("fixture port remains open after cleanup")
            time.sleep(.05)


def run_case(root, args, blocker, profile="baseline", measured=False, ssh=None, rejected=False,
             generation_idle_seconds=None):
    coordinator_config, ports = prepare_case(
        root, args, blocker, profile, measured, ssh, generation_idle_seconds=generation_idle_seconds
    )
    action = "rpc-chat" if blocker or rejected else "rpc-compare"
    before_cpu = resource.getrusage(resource.RUSAGE_CHILDREN)
    result = subprocess.run(
        [args.runner, action, coordinator_config, "--confirm-isolated-lab"],
        input=b"ab", capture_output=True, timeout=100, check=False,
    )
    cpu = resource.getrusage(resource.RUSAGE_CHILDREN)
    fixture_cpu_ms = 1000 * (cpu.ru_utime + cpu.ru_stime - before_cpu.ru_utime - before_cpu.ru_stime)
    sample = None
    stderr = result.stderr.decode("utf-8")
    if rejected:
        if result.returncode == 0 or result.stdout or "stream_complete" in stderr:
            raise RuntimeError("an invalid SSH identity admitted generation")
        if "remote worker cleanup remains unconfirmed" not in stderr:
            raise RuntimeError(f"SSH rejection failed for an unrelated reason: {stderr}")
    elif blocker:
        if result.returncode == 0 or result.stdout or "stream_complete" in stderr:
            raise RuntimeError("an incompatible layer plan admitted generation")
        if "reviewed layer split was not observed" not in stderr:
            raise RuntimeError(f"wrong-layer case failed for an unrelated reason: {stderr}")
    else:
        if result.returncode != 0:
            raise RuntimeError(stderr)
        events = [json.loads(line) for line in result.stdout.splitlines()]
        content = "".join(e["content"] for e in events if e["type"] == "text")
        if content != "aaaa" or events[-1]["type"] != "done":
            raise RuntimeError("unexpected synthetic generation")
        counters = [json.loads(line) for line in stderr.splitlines() if line.startswith("{")]
        if not any(r.get("same_text") is True for r in counters):
            raise RuntimeError("distributed generation differs from its synthetic baseline")
        sample = next((r for r in counters
                       if r.get("measurement") == "coordinator_loopback_payload_not_wire_bytes"), None)
        if not sample or sample["generation_request_bytes"] <= 0 or sample["generation_response_bytes"] <= 0:
            raise RuntimeError("bidirectional RPC payload was not observed")
        if sample["relay_profile"] != profile or sample["connections_through_generation"] < 1:
            raise RuntimeError("the reviewed relay profile was not observed")
        expected_bytes = 128 * 1024 if profile == "bulk" else 32 * 1024
        if (sample["relay_buffer_bytes_per_direction"] != expected_bytes
            or sample["relay_tcp_nodelay"] != (profile == "low_latency")
            or sample["relay_max_user_buffer_bytes"] != 16 * expected_bytes):
            raise RuntimeError("wrong relay settings or memory bound")
        if measured:
            phases = sample["generation_phases"]
            baseline = next(r["local_phases"] for r in counters if r.get("same_text") is True)
            if (not phases or not baseline or phases["completion_tokens"] != 4
                or phases["prompt_tokens"] != baseline["prompt_tokens"]
                or sample["generation_request_write_calls"] <= 0
                or sample["generation_response_write_calls"] <= 0):
                raise RuntimeError("missing native phases, token parity or write observations")
        sample["fixture_child_cpu_ms"] = fixture_cpu_ms
        if "local_layers=1 remote_layers=1" not in stderr \
                or "remote_cleanup=direct_child_reaped" not in stderr:
            raise RuntimeError("layer observation or managed worker receipt absent")
    confirm_ports_closed(ports)
    return sample


def compare_transport(root, args):
    profiles = ["baseline", "low_latency", "bulk"]
    results = {p: [] for p in profiles}
    # Rotate first position to avoid giving one profile all cold starts.
    for index in range(len(profiles)):
        for p in profiles[index:] + profiles[:index]:
            results[p].append(run_case(root, args, blocker=False, profile=p, measured=True))
    summary = {}
    for p, samples in results.items():
        fields = ["load_ms", "generation_wall_ms", "load_request_bytes", "load_response_bytes",
                  "generation_request_bytes", "generation_response_bytes",
                  "generation_request_write_calls", "generation_response_write_calls",
                  "fixture_child_cpu_ms"]
        row = {f: round(statistics.median(sample[f] for sample in samples), 3) for f in fields}
        for f in ("first_visible_ms", "prefill_ms", "decode_ms"):
            row[f] = round(statistics.median(s["generation_phases"][f] for s in samples), 3)
        row["runs"] = len(samples)
        row["max_relay_user_buffer_bytes"] = samples[0]["relay_max_user_buffer_bytes"]
        summary[p] = row
    print(json.dumps({"schema": 1, "transport": "loopback_fixture_not_ssh_or_wire",
                      "comparison": "native_cpu_transport_profiles_synthetic", "medians": summary}))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--upstream", type=Path, required=True)
    parser.add_argument("--native-bin", type=Path, required=True)
    parser.add_argument("--runner", type=Path, required=True)
    parser.add_argument("--work-dir", type=Path, required=True)
    parser.add_argument("--transport-matrix", action="store_true")
    args = parser.parse_args()
    source = subprocess.check_output(
        ["git", "-C", args.upstream, "rev-parse", "HEAD"], text=True
    ).strip()
    if source != COMMIT:
        raise SystemExit("expected the pinned upstream commit")
    with tempfile.TemporaryDirectory(dir=args.work_dir.resolve(strict=True)) as scratch:
        root = Path(scratch)
        script = Path(__file__).with_name("f20_loopback_transport_fixture.py").read_text(
            encoding="utf-8"
        )
        python = Path(sys.executable).resolve(strict=True)
        if " " in str(python):
            raise SystemExit("use a Python interpreter path without spaces")
        private_file(root / "fixture-transport", f"#!{python}\n{script}")
        (root / "fixture-transport").chmod(0o700)
        for file in ("known-hosts-fixture", "identity-fixture"):
            private_file(root / file, "fixture only; not a credential\n")
        synthetic_model(root / "synthetic.gguf")
        run_case(root, args, blocker=False)
        run_case(root, args, blocker=True)
        if args.transport_matrix:
            compare_transport(root, args)
    print("PASS: real two-process CPU RPC and exact baseline, wrong split blocked, ports closed")


if __name__ == "__main__":
    main()
