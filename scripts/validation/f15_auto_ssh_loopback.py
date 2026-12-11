"""Hermetic selection across separate SSH endpoints on the same host."""
from contextlib import contextmanager, ExitStack
import hashlib
import json
from pathlib import Path
import secrets
import shlex
import socket
import subprocess
import sys
import tempfile
import time

if not (len(sys.argv) > 1 and sys.argv[1] == "--drop-result"):
    from f15_remote_ssh_loopback import DAEMON, BRIDGE, GGUF, USER, key, sha, configured_profile, daemon


@contextmanager
def endpoint(root, priority, drop_result=False):
    root.mkdir(mode=0o700)
    state = root / "state"
    state.mkdir(mode=0o700)
    host_key = key(root / "host")
    client = key(root / "client")
    (root / "authorized").write_text("restrict " + " ".join(client) + "\n")
    (root / "authorized").chmod(0o600)
    with socket.socket() as reserve:
        reserve.bind(("127.0.0.1", 0))
        port = reserve.getsockname()[1]
    (root / "known").write_text(f"[127.0.0.1]:{port} " + " ".join(host_key) + "\n")
    identity = secrets.token_hex(32)
    bridge_hash = sha(BRIDGE)
    forced = [DAEMON, "f15-remote-serve", str(state), identity, BRIDGE, bridge_hash, GGUF, sha(GGUF)]
    if drop_result:
        forced = [sys.executable, str(Path(__file__).resolve()), "--drop-result", *forced]
    config = root / "sshd.conf"
    config.write_text("\n".join([
        "ListenAddress 127.0.0.1", f"Port {port}", f"HostKey {root / 'host'}",
        f"PidFile {root / 'pid'}", f"AuthorizedKeysFile {root / 'authorized'}",
        f"AllowUsers {USER}", "UsePAM no", "PasswordAuthentication no",
        "KbdInteractiveAuthentication no", "AuthenticationMethods publickey",
        "DisableForwarding yes", "PermitTTY no", f"ForceCommand exec {shlex.join(forced)}",
    ]) + "\n")
    with (root / "server.log").open("w+") as log:
        process = subprocess.Popen(
            ["/usr/sbin/sshd", "-D", "-e", "-f", str(config)],
            stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=log,
        )
        try:
            for _ in range(50):
                if process.poll() is not None:
                    log.seek(0)
                    raise RuntimeError(log.read())
                try:
                    with socket.create_connection(("127.0.0.1", port), timeout=0.1):
                        break
                except OSError:
                    time.sleep(0.05)
            else:
                raise RuntimeError("loopback sshd did not become ready")
            yield {
                "priority": priority, "host": "127.0.0.1", "port": port, "user": USER,
                "known_hosts": str(root / "known"), "identity": str(root / "client"),
                "endpoint": identity, "bridge_sha256": bridge_hash,
            }, state
        finally:
            process.terminate()
            try:
                process.wait(timeout=3)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait()


def deliberately_drop_result(command):
    """Test fault after confirmed endpoint execution; still real SSH + llama.cpp."""
    with subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE) as worker:
        worker.stdin.write(sys.stdin.buffer.readline())
        worker.stdin.flush()
        sys.stdout.buffer.write(worker.stdout.readline())
        sys.stdout.buffer.flush()
        worker.stdin.write(sys.stdin.buffer.readline())
        worker.stdin.close()
        result = json.loads(worker.stdout.readline())
        assert result["status"] == "complete", result
        assert worker.wait(timeout=10) == 0
    return 42


def main():
    with tempfile.TemporaryDirectory(prefix="f15-auto-") as directory, ExitStack() as stack:
        root = Path(directory)
        prefix = configured_profile(root)
        inventory = root / "inventory.json"
        first, first_state = stack.enter_context(endpoint(root / "a", 1))
        second, second_state = stack.enter_context(endpoint(root / "b", 2))

        def run(*nodes):
            inventory.write_text(json.dumps({"version": 1, "nodes": nodes}))
            inventory.chmod(0o600)
            return subprocess.run(
                [DAEMON, *map(str, prefix), "run-auto", "2", "reader",
                 str(inventory), "8", "--confirm-auto-remote"],
                input=b"hello\n", capture_output=True, timeout=20,
            )

        def complete(result, chosen):
            assert result.returncode == 0, result.stderr.decode()
            payload = json.loads(result.stdout)
            assert payload["selected"]["endpoint"] == chosen["endpoint"], payload
            assert payload["remote"]["offer"]["version"] == 2, payload
            assert payload["remote"]["offer"]["prompt_sha256"] != hashlib.sha256(b"hello").hexdigest()
            assert payload["remote"]["result"] == {"text": "aaa", "prompt_tokens": 5, "completion_tokens": 3}
            return payload

        active = first_state / "active-f15-worker"
        active.write_text("synthetic busy slot")
        other_active = second_state / "active-f15-worker"
        other_active.write_text("synthetic busy slot")
        unavailable = run(second, first)
        assert unavailable.returncode and not unavailable.stdout
        assert b"no prompt sent" in unavailable.stderr
        assert not list(first_state.glob("receipt-*")) and not list(second_state.glob("receipt-*"))
        other_active.unlink()  # Synthetic fixture only.

        result = complete(run(second, first), second)
        assert result["unavailable"] == [first["endpoint"]]
        assert not list(first_state.glob("receipt-*"))
        assert len(list(second_state.glob("receipt-*"))) == 1
        active.unlink()  # Synthetic marker only, never a real unknown worker.

        result = complete(run(second, first), first)
        assert result["unavailable"] == []
        assert len(list(first_state.glob("receipt-*"))) == 1
        assert len(list(second_state.glob("receipt-*"))) == 1

        fault, fault_state = stack.enter_context(endpoint(root / "fault", 0, drop_result=True))
        failed = run(fault, second)
        assert failed.returncode and not failed.stdout, failed
        assert b"outcome unknown" in failed.stderr, failed.stderr
        assert len(list(fault_state.glob("receipt-*"))) == 1
        assert not (fault_state / "active-f15-worker").exists()
        # The second healthy endpoint was never given the prompt.
        assert len(list(second_state.glob("receipt-*"))) == 1
        page = json.loads(daemon(*prefix, "remote-status"))
        rows = page["attempts"]
        assert [row["dispatch"]["endpoint"] for row in rows] == [
            second["endpoint"], first["endpoint"], fault["endpoint"],
        ]
        for row in rows[:2]:
            assert row["state"] == {
                "status": "complete", "prompt_tokens": 5, "completion_tokens": 3,
            }
        assert rows[-1]["state"] == {"status": "outcome_unknown"}
        uncertain_id = rows[-1]["dispatch"]["attempt"]
        assert json.loads(daemon(*prefix, "remote-status", "--attempt", uncertain_id))["attempts"] == [rows[-1]]
        again = run(fault, second)
        assert again.returncode and not again.stdout
        assert len(list(fault_state.glob("receipt-*"))) == 1
        assert len(list(second_state.glob("receipt-*"))) == 1
        assert json.loads(daemon(*prefix, "remote-status")) == page
        journal = (prefix[-1] / "remote-history.v1.json").read_text()
        assert all(value not in journal for value in ("hello", '"text"', "prompt_sha256", "127.0.0.1"))
        print("PASS: SSH selection, no replay after lost reply, and scoped durable lifecycle")


if __name__ == "__main__":
    if len(sys.argv) > 1 and sys.argv[1] == "--drop-result":
        # SSH starts a fresh process without the fixture environment.
        raise SystemExit(deliberately_drop_result(sys.argv[2:]))
    main()
