"""Hermetic OpenSSH + F15 GGUF test. No external hosts or system sshd config."""
import hashlib
import json
import os
from pathlib import Path
import pwd
import secrets
import shlex
import socket
import subprocess
import sys
import tempfile
import time

DAEMON = str(Path(os.environ["RUSTOLLAMA_F15_DAEMON"]).resolve(strict=True))
BRIDGE = str(Path(os.environ["RUSTOLLAMA_F15_LLAMA_BRIDGE"]).resolve(strict=True))
GGUF = str(Path(os.environ["RUSTOLLAMA_F15_GGUF"]).resolve(strict=True))
USER = pwd.getpwuid(os.getuid()).pw_name
ENDPOINT = secrets.token_hex(32)


def sha(path):
    return hashlib.sha256(Path(path).read_bytes()).hexdigest()


def key(name):
    subprocess.run(["/usr/bin/ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-f", str(name)], check=True)
    return Path(f"{name}.pub").read_text().split()[:2]


def daemon(*args, data=b""):
    return subprocess.run([DAEMON, *map(str, args)], input=data, capture_output=True,
                          check=True, timeout=15).stdout

def configured_profile(root):
    db, catalog, store = (root / f for f in ("instance", "catalog", "store"))
    for d in (db, catalog, store):
        d.mkdir(mode=0o700)


    for verb, extra in [
        ("init", []), ("bind-local-owner", ["owner"]),
        ("lab-create-workspace", ["workspace"]), ("lab-create-project", ["project", "workspace"]),
        ("lab-create-chat", ["chat"]), ("lab-bind-project", ["chat", "project"]),
    ]:
        daemon(verb, db, *extra)
    prefix = ["subagents", db, "chat", catalog]
    daemon(*prefix, "init")
    daemon(*prefix, "create", "0", data=json.dumps({
        "id": "reader", "role": "reviewer", "local_model": "local-only-placeholder",
        "tools": [], "node": "automatic",
    }).encode())
    probe = str(Path(DAEMON).with_name("model-store-probe"))
    imported = subprocess.run(
        [probe, "import", str(store), GGUF, "262144", "524288", "65536"],
        capture_output=True, check=True, timeout=10,
    )
    manifest = json.loads(imported.stdout)["manifest_sha256"]
    daemon(*prefix, "select-model", "1", "reader", store, manifest)
    return prefix


def main():
    with tempfile.TemporaryDirectory(prefix="f15-ssh-") as directory:
        root = Path(directory)
        state = root / "state"
        state.mkdir(mode=0o700)
        host = key(root / "host")
        client = key(root / "client")
        (root / "authorized").write_text("restrict " + " ".join(client) + "\n")
        (root / "authorized").chmod(0o600)
        with socket.socket() as reserve:
            reserve.bind(("127.0.0.1", 0))
            port = reserve.getsockname()[1]
        host_alias = f"[127.0.0.1]:{port}"
        (root / "known").write_text(host_alias + " " + " ".join(host) + "\n")
        (root / "wrong").write_text(host_alias + " " + " ".join(client) + "\n")
        bridge_sha, gguf_sha = sha(BRIDGE), sha(GGUF)
        forced = shlex.join([DAEMON, "f15-remote-serve", str(state), ENDPOINT, BRIDGE, bridge_sha, GGUF, gguf_sha])
        config = root / "sshd.conf"
        config.write_text("\n".join([
            "ListenAddress 127.0.0.1", f"Port {port}", f"HostKey {root / 'host'}",
            f"PidFile {root / 'pid'}", f"AuthorizedKeysFile {root / 'authorized'}",
            f"AllowUsers {USER}", "UsePAM no", "PasswordAuthentication no",
            "KbdInteractiveAuthentication no", "AuthenticationMethods publickey",
            "DisableForwarding yes", "PermitTTY no", "LogLevel VERBOSE",
            f"ForceCommand exec {forced}",
        ]) + "\n")
        with (root / "server.log").open("w+") as log:
            server = subprocess.Popen(
                ["/usr/sbin/sshd", "-D", "-e", "-f", str(config)],
                stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=log,
            )
            try:
                for _ in range(50):
                    if server.poll() is not None:
                        log.seek(0)
                        raise RuntimeError(log.read())
                    try:
                        with socket.create_connection(("127.0.0.1", port), timeout=0.1):
                            break
                    except OSError:
                        time.sleep(0.05)
                else:
                    raise RuntimeError("loopback sshd did not become ready")

                def run(pin, endpoint):
                    return subprocess.run([
                        DAEMON, "f15-remote-run", "127.0.0.1", str(port), USER, str(root / pin),
                        str(root / "client"), endpoint, bridge_sha, gguf_sha, "8", "--confirm-remote",
                    ], input=b"hello\n", capture_output=True, timeout=15)

                wrong_host = run("wrong", ENDPOINT)
                assert wrong_host.returncode and not wrong_host.stdout and not list(state.iterdir())
                wrong_endpoint = run("known", secrets.token_hex(32))
                assert wrong_endpoint.returncode and not wrong_endpoint.stdout and not list(state.iterdir())
                result = run("known", ENDPOINT)
                if result.returncode:
                    log.seek(0)
                    raise RuntimeError(f"{result.stderr.decode()}\n{log.read()}")
                response = json.loads(result.stdout)
                assert response["status"] == "complete", response
                assert response["result"] == {"text": "aaa", "prompt_tokens": 5, "completion_tokens": 3}
                assert len(list(state.glob("receipt-*"))) == 1
                assert not (state / "active-f15-worker").exists()
                # Exercise the actual owner-facing profile command, not just
                # the lower-level transport. Every record is synthetic.
                prefix = configured_profile(root)

                connection = ["127.0.0.1", str(port), USER, str(root / "known"), str(root / "client"),
                              ENDPOINT, bridge_sha, "8", "--confirm-remote"]
                reply = json.loads(daemon(*prefix, "run-remote", "2", "reader", *connection, data=b"hello\n"))
                assert reply["profile"] == "reader" and reply["revision"] == 2
                assert reply["remote"]["result"] == response["result"]
                assert reply["remote"]["offer"]["model_sha256"] == gguf_sha
                _, db, chat, catalog = prefix
                verify = Path(__file__).with_name("f15_two_host_acceptance.py")
                guarded = subprocess.run([
                    sys.executable, str(verify), "--daemon", DAEMON, "--instance", str(db),
                    "--chat", chat, "--catalog", str(catalog), "--revision", "2", "--agent", "reader",
                    "--host", "127.0.0.1", "--port", str(port), "--user", USER,
                    "--known-hosts", str(root / "known"), "--identity", str(root / "client"),
                    "--endpoint", ENDPOINT, "--bridge-sha256", bridge_sha, "--confirm-authorized-node",
                ], capture_output=True, timeout=15)
                assert guarded.returncode and not guarded.stdout, guarded.stdout
                assert len(list(state.glob("receipt-*"))) == 2, "loopback proof must fail before launch"
                attempt = reply["remote"]["offer"]["attempt"]
                history = json.loads(daemon(*prefix, "remote-status", "--attempt", attempt))
                assert history["attempts"] == [{
                    "dispatch": {
                        "attempt": attempt, "endpoint": ENDPOINT, "agent": "reader",
                        "revision": 2, "model_sha256": gguf_sha, "token_budget": 8,
                    },
                    "state": {"status": "complete", "prompt_tokens": 5, "completion_tokens": 3},
                }]
                assert json.loads(daemon(*prefix, "remote-status")) == history
                inventory = json.loads(daemon(*prefix, "nodes"))
                daemon(*prefix, "select-node", "2", "reader", "--confirm", "local-cpu", inventory["nodes"][0]["host_key"])
                denied = subprocess.run([DAEMON, *map(str, prefix), "run-remote", "3", "reader", *connection],
                                        input=b"hello\n", capture_output=True, timeout=10)
                assert denied.returncode and not denied.stdout and b"cannot replace a pinned node" in denied.stderr
                assert len(list(state.glob("receipt-*"))) == 2
                print("PASS: real OpenSSH + llama.cpp, pinned host/endpoint/model, durable release, and guarded same-host refusal")
            finally:
                server.terminate()
                try:
                    server.wait(timeout=3)
                except subprocess.TimeoutExpired:
                    server.kill()
                    server.wait()


if __name__ == "__main__":
    main()
