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
import subprocess
import sys
import tempfile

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


def free_ports():
    sockets = [socket.socket() for _ in range(3)]
    try:
        for sock in sockets:
            sock.bind(("127.0.0.1", 0))
        return [sock.getsockname()[1] for sock in sockets]
    finally:
        for sock in sockets:
            sock.close()


def run_case(root, args, blocker):
    ports = free_ports()
    server, forward, worker = ports
    native = args.native_bin
    worker_config, coordinator_config = root / "worker.json", root / "coordinator.json"
    private_file(worker_config, json.dumps({
        "source_commit": COMMIT, "rpc_server": artifact(native / "ggml-rpc-server"),
        "private_dir": str(root), "worker_port": worker, "device": "CPU", "threads": 2,
        "startup_seconds": 15, "lifetime_seconds": 90,
    }))
    private_file(coordinator_config, json.dumps({
        "source_commit": COMMIT, "llama_server": artifact(native / "llama-server"),
        "model": artifact(root / "synthetic.gguf"), "private_dir": str(root),
        "server_port": server, "local_device": "CPU", "repeating_layers": 3 if blocker else 2,
        "local_layers": 2 if blocker else 1, "context": 256, "max_output": 4,
        "threads": 2, "startup_seconds": 25, "generation_seconds": 15,
        "ssh": {
            "client": artifact(root / "fixture-transport"),
            "known_hosts": str(root / "known-hosts-fixture"), "identity": str(root / "identity-fixture"),
            "host": "192.168.10.20", "user": "fixture", "ssh_port": 22,
            "forward_port": forward, "worker_port": worker,
            "managed_worker": {"launcher": str(args.runner.resolve(strict=True)), "manifest": str(worker_config)},
        },
    }))
    action = "rpc-chat" if blocker else "rpc-compare"
    result = subprocess.run(
        [args.runner, action, coordinator_config, "--confirm-isolated-lab"],
        input=b"ab", capture_output=True, timeout=100, check=False,
    )
    stderr = result.stderr.decode("utf-8")
    if blocker:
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
        if not any(r.get("generation_request_bytes", 0) > 0
                   and r.get("generation_response_bytes", 0) > 0 for r in counters):
            raise RuntimeError("bidirectional RPC payload was not observed")
        if "local_layers=1 remote_layers=1" not in stderr \
                or "remote_cleanup=direct_child_reaped" not in stderr:
            raise RuntimeError("layer observation or managed worker receipt absent")
    for number in ports:
        with socket.socket() as verify:
            verify.settimeout(1)
            if verify.connect_ex(("127.0.0.1", number)) == 0:
                raise RuntimeError("fixture port remains open after cleanup")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--upstream", type=Path, required=True)
    parser.add_argument("--native-bin", type=Path, required=True)
    parser.add_argument("--runner", type=Path, required=True)
    parser.add_argument("--work-dir", type=Path, required=True)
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
    print("PASS: real two-process CPU RPC and exact baseline, wrong split blocked, ports closed")


if __name__ == "__main__":
    main()
