"""Prove the managed RPC path through real OpenSSH on a disposable loopback.

Requires installed OpenSSH client/server/keygen and the already reviewed CPU
llama.cpp binaries. No privileges, global SSH config changes or model downloads.
"""
import argparse
from contextlib import contextmanager
import json
import os
from pathlib import Path
import pwd
import re
import shutil
import socket
import subprocess
import sys
import tempfile
import time

from f20_real_two_process_fixture import COMMIT, artifact, free_ports, private_file, run_case, synthetic_model
from f23_openssh_fault_fixture import verify_interruption
from f23_openssh_worker_stall_fixture import verify_worker_stall
from f23_route_campaign_fixture import verify_campaign


def executable(name):
    value = shutil.which(name)
    if value is None:
        raise RuntimeError(f"OpenSSH fixture dependency missing: {name}")
    return Path(value).resolve(strict=True)


def safe(path):
    value = str(path)
    if len(value) > 240 or not re.fullmatch(r"/[A-Za-z0-9._/-]+", value):
        raise RuntimeError("fixture requires simple absolute Unix paths")
    return value


def new_key(keygen, target):
    subprocess.run([keygen, "-q", "-t", "ed25519", "-N", "", "-C", "rustollama-fixture",
                    "-f", target], check=True, timeout=10)
    public = Path(f"{target}.pub").read_text(encoding="ascii").split()
    if len(public) != 3 or public[0] != "ssh-ed25519":
        raise RuntimeError("OpenSSH did not write the expected fixture key")
    return " ".join(public[:2])


@contextmanager
def daemon(sshd, config, log, port):
    checked = subprocess.run([sshd, "-t", "-f", config], capture_output=True, timeout=10, check=False)
    if checked.returncode:
        raise RuntimeError(f"OpenSSH rejected isolated fixture configuration: {checked.stderr.decode()}")
    with log.open("wb") as error, subprocess.Popen(
        [sshd, "-D", "-e", "-f", config], stdin=subprocess.DEVNULL,
        stdout=subprocess.DEVNULL, stderr=error,
    ) as proc:
        try:
            until = time.monotonic() + 8
            while proc.poll() is None and time.monotonic() < until:
                try:
                    with socket.create_connection(("127.0.0.1", port), timeout=.25):
                        break
                except OSError:
                    time.sleep(.05)
            else:
                raise RuntimeError("isolated OpenSSH never reached readiness")
            yield
        except BaseException:
            tail = log.read_text(encoding="utf-8", errors="replace").splitlines()[-24:]
            if tail:
                print("Isolated sshd diagnostics:\n" + "\n".join(tail))
            raise
        finally:
            if proc.poll() is None:
                proc.terminate()
                try:
                    proc.wait(timeout=4)
                except subprocess.TimeoutExpired:
                    proc.kill()
                    proc.wait(timeout=4)
    with socket.socket() as verify:
        verify.settimeout(.5)
        if verify.connect_ex(("127.0.0.1", port)) == 0:
            raise RuntimeError("isolated OpenSSH listener still open")


def check_refusal(ssh, port, user, known, identity, target, reason):
    reply = subprocess.run([
        ssh, "-F", "/dev/null", "-T", "-o", "BatchMode=yes", "-o", "StrictHostKeyChecking=yes",
        "-o", "GlobalKnownHostsFile=/dev/null", "-o", f"UserKnownHostsFile={known}",
        "-o", "IdentitiesOnly=yes", "-o", "IdentityAgent=none", "-o", "PreferredAuthentications=publickey",
        "-o", "ConnectTimeout=5", "-i", identity, "-p", str(port),
        "-W", f"127.0.0.1:{target}", "--", f"{user}@127.0.0.1",
    ], stdin=subprocess.DEVNULL, capture_output=True, timeout=10, check=False)
    if reply.returncode == 0 or reply.stdout or reason not in reply.stderr.decode("utf-8", errors="replace"):
        raise RuntimeError(f"expected OpenSSH refusal missing: {reply.stderr.decode(errors='replace')}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--upstream", type=Path, required=True)
    parser.add_argument("--native-bin", type=Path, required=True)
    parser.add_argument("--runner", type=Path, required=True)
    parser.add_argument("--work-dir", type=Path, required=True)
    parser.add_argument("--route-campaign-iperf", type=Path)
    parser.add_argument("--route-campaign-ip", type=Path)
    args = parser.parse_args()
    if os.getuid() == 0:
        raise SystemExit("use a non-root disposable fixture account")
    user = pwd.getpwuid(os.getuid()).pw_name
    if not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9_-]{0,31}", user):
        raise SystemExit("fixture requires an ordinary local Unix account")
    source = subprocess.check_output(
        ["git", "-C", args.upstream, "rev-parse", "HEAD"], text=True
    ).strip()
    if source != COMMIT:
        raise SystemExit("expected the pinned upstream commit")
    ssh, sshd, keygen = map(executable, ["ssh", "sshd", "ssh-keygen"])
    print(subprocess.check_output([ssh, "-V"], stderr=subprocess.STDOUT, text=True).strip())
    os.umask(0o077)
    with tempfile.TemporaryDirectory(dir=args.work_dir.resolve(strict=True)) as scratch:
        root = Path(scratch)
        ssh_port, worker_port = free_ports(2)
        host = new_key(keygen, root / "host")
        wrong_host = new_key(keygen, root / "other-host")
        user_key = new_key(keygen, root / "client")
        new_key(keygen, root / "other-client")
        known = root / "known_hosts"
        untrusted = root / "wrong_known_hosts"
        private_file(known, f"[127.0.0.1]:{ssh_port} {host}\n")
        private_file(untrusted, f"[127.0.0.1]:{ssh_port} {wrong_host}\n")
        worker_command = (
            f"exec {safe(args.runner.resolve(strict=True))} rpc-worker-managed "
            f"{safe(root / 'worker.json')} --confirm-isolated-lab"
        )
        keys = root / "authorized_keys"
        private_file(keys, f'restrict,port-forwarding,permitopen="127.0.0.1:{worker_port}" {user_key}\n')
        config = root / "sshd_config"
        private_file(config, "\n".join([
            "AddressFamily inet", "ListenAddress 127.0.0.1", f"Port {ssh_port}",
            f"HostKey {safe(root / 'host')}", f"PidFile {safe(root / 'sshd.pid')}",
            f"AuthorizedKeysFile {safe(keys)}", f"AllowUsers {user}", f"ForceCommand {worker_command}",
            "HostKeyAlgorithms ssh-ed25519", "PubkeyAcceptedAlgorithms ssh-ed25519",
            "StrictModes yes", "PermitRootLogin no", "UsePAM no", "UseDNS no",
            "PubkeyAuthentication yes", "AuthenticationMethods publickey",
            "PasswordAuthentication no", "KbdInteractiveAuthentication no",
            "AllowTcpForwarding local", f"PermitOpen 127.0.0.1:{worker_port}",
            "AllowStreamLocalForwarding no", "AllowAgentForwarding no",
            "X11Forwarding no", "PermitTTY no", "PermitTunnel no", "PermitUserRC no",
            "PermitUserEnvironment no", "GatewayPorts no", "MaxSessions 1", "LogLevel VERBOSE",
        ]) + "\n")
        synthetic_model(root / "synthetic.gguf")
        peer = {
            "client": artifact(ssh), "known_hosts": str(known), "identity": str(root / "client"),
            "host": "127.0.0.1", "ssh_port": ssh_port, "worker_port": worker_port,
            "user": user, "loopback_fixture": True,
        }
        with daemon(sshd, config, root / "server.log", ssh_port):
            with socket.create_server(("127.0.0.1", 0)) as blocked:
                blocked.settimeout(.2)
                other_port = blocked.getsockname()[1]
                check_refusal(ssh, ssh_port, user, known, root / "client", other_port,
                              "administratively prohibited")
                try:
                    blocked.accept()
                except TimeoutError:
                    pass
                else:
                    raise RuntimeError("unapproved TCP destination received a connection")
            check_refusal(ssh, ssh_port, user, untrusted, root / "client", worker_port,
                          "Host key verification failed")
            check_refusal(ssh, ssh_port, user, known, root / "other-client", worker_port,
                          "Permission denied")
            run_case(root, args, blocker=False, ssh={**peer, "known_hosts": str(untrusted)}, rejected=True)
            run_case(root, args, blocker=False, ssh={**peer, "identity": str(root / "other-client")}, rejected=True)
            report = run_case(root, args, blocker=False, ssh=peer, measured=True)
            if report["ssh_loopback_fixture_requested"] is not True:
                raise RuntimeError("the managed loopback safety gate was not observed")
            run_case(root, args, blocker=True, ssh=peer)
            verify_interruption(root, args, peer, host)
            verify_interruption(root, args, peer, host, silent=True)
            verify_interruption(root, args, peer, host, silent=True, liveness="quick")
            if sys.platform == "linux":
                verify_worker_stall(root, args, peer, host)
            else:
                print("SKIP: freezing the reviewed worker requires a Linux pidfd")
            recovered = run_case(root, args, blocker=False, ssh={**peer, "liveness": "quick"},
                                 measured=True, generation_idle_seconds=2)
            if (recovered["ssh_liveness_profile"], recovered["ssh_server_alive_interval_s"],
                recovered["ssh_server_alive_count_max"], recovered["generation_idle_seconds"]) != ("quick", 1, 2, 2):
                raise RuntimeError("fresh quick invocation did not apply the reviewed keepalive")
            print("PASS: fresh reviewed invocation can run after fixture cleanup with quick liveness")
            print(json.dumps({
                "schema": 1, "transport": "real_openssh_over_loopback_not_physical_lan",
                "relay_generation_sent_bytes": report["generation_request_bytes"],
                "relay_generation_received_bytes": report["generation_response_bytes"],
                "generation_phases": report["generation_phases"], "placement": "one_local_one_rpc",
            }))
            if args.route_campaign_iperf:
                verify_campaign(root, args, peer, args.route_campaign_iperf, args.route_campaign_ip)
        print("PASS: OpenSSH verified host/client identity, exact forwarding scope, native RPC parity and cleanup")


if __name__ == "__main__":
    main()
