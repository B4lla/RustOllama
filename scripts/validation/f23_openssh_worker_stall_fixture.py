"""Freeze only the fixture's reviewed native worker while preserving OpenSSH."""
from contextlib import suppress
import json
import os
from pathlib import Path
import selectors
import signal
import subprocess
import sys
import time

from f20_real_two_process_fixture import confirm_ports_closed, prepare_case, private_file
from f23_openssh_fault_fixture import cuttable, until_progress


def fixture_launcher(root, binary):
    interpreter = Path(sys.executable).resolve(strict=True)
    if " " in str(interpreter):
        raise RuntimeError("the worker fixture requires an interpreter path without spaces")
    launcher = root / "owned-worker-launcher"
    pidfile = root / "owned-worker.pid"
    private_file(launcher, (
        f"#!{interpreter}\n"
        "import os, sys\n"
        f"with open({str(pidfile)!r}, 'x', encoding='ascii') as marker:\n"
        "    marker.write(str(os.getpid()))\n"
        f"os.execv({str(binary)!r}, [{str(binary)!r}, *sys.argv[1:]])\n"
    ))
    launcher.chmod(0o700)
    return launcher, pidfile


def checked_pidfd(marker, root, binary, port):
    # This file is created by the verified launcher in the private fixture,
    # never by SSH data or a userspace process discovery mechanism.
    pid = int(marker.read_text(encoding="ascii"))
    if pid <= 1 or pid == os.getpid():
        raise RuntimeError("invalid test child identity")
    fd = os.pidfd_open(pid)
    try:
        proc = Path("/proc") / str(pid)
        if ((proc / "exe").resolve(strict=True) != binary
            or (proc / "cwd").resolve(strict=True) != root):
            raise RuntimeError("fixture worker identity changed")
        argv = (proc / "cmdline").read_bytes().split(b"\0")
        if b"--port" not in argv or argv[argv.index(b"--port") + 1] != str(port).encode("ascii"):
            raise RuntimeError("fixture worker is not the selected RPC listener")
        return fd, proc
    except BaseException:
        os.close(fd)
        raise


def confirm_stop(proc):
    until = time.monotonic() + .6
    while time.monotonic() < until:
        status = (proc / "status").read_text(encoding="ascii")
        if any(line.startswith("State:\tT") for line in status.splitlines()):
            return
        time.sleep(.01)
    raise RuntimeError("native worker was not observed in stopped state")


def verify_worker_stall(root, args, peer, host_key):
    if sys.platform != "linux" or not hasattr(os, "pidfd_open") or not hasattr(signal, "pidfd_send_signal"):
        raise RuntimeError("worker stall uses a Linux process handle via Python 3.9+")
    native = (args.native_bin / "ggml-rpc-server").resolve(strict=True)
    launcher, pidfile = fixture_launcher(root, native)
    with cuttable(peer["ssh_port"], peer["worker_port"]) as link:
        known = root / "stall_known_hosts"
        private_file(known, f"[127.0.0.1]:{link.port} {host_key}\n")
        via_link = {**peer, "ssh_port": link.port, "known_hosts": str(known), "liveness": "quick"}
        review, ports = prepare_case(root, args, blocker=False, ssh=via_link, max_output=32,
                                     worker_executable=launcher, generation_idle_seconds=2)
        command = [args.runner, "rpc-chat", review, "--confirm-isolated-lab"]
        with subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                              stderr=subprocess.PIPE, bufsize=0) as coord:
            fd = None
            try:
                coord.stdin.write(b"ab")
                coord.stdin.close()
                coord.stdin = None
                before = until_progress(coord.stderr, 30)
                fd, proc = checked_pidfd(pidfile, root, native, peer["worker_port"])
                frozen_at = time.monotonic()
                signal.pidfd_send_signal(fd, signal.SIGSTOP)
                confirm_stop(proc)
                output, after = coord.communicate(timeout=13)
                elapsed_ms = round((time.monotonic() - frozen_at) * 1000)
                diagnostic = before + after
                if coord.returncode == 0 or output or b"distributed_lab_complete" in diagnostic:
                    raise RuntimeError("stalled worker published partial output or claimed completion")
                if (b"distributed generation stopped making text progress" not in diagnostic
                    or b"rpc_failed_attempt_remote_child_reaped_v1" not in diagnostic
                    or b"remote worker cleanup remains unconfirmed" in diagnostic
                    or b"authenticated forwarding ended" in diagnostic or elapsed_ms >= 13000):
                    raise RuntimeError(f"worker stall did not abort and reap over live SSH: {diagnostic.decode(errors='replace')}")
                with selectors.DefaultSelector() as selector:
                    selector.register(fd, selectors.EVENT_READ)
                    if not selector.select(timeout=1):
                        raise RuntimeError("owned process handle did not confirm worker exit")
            finally:
                if fd is not None:
                    # Fallback only for the exact, verified fixture child.
                    with suppress(ProcessLookupError):
                        signal.pidfd_send_signal(fd, signal.SIGKILL)
                    os.close(fd)
                if coord.poll() is None:
                    coord.terminate()
                    try:
                        coord.wait(timeout=4)
                    except subprocess.TimeoutExpired:
                        coord.kill()
                        coord.wait(timeout=4)
        confirm_ports_closed(ports, wait_seconds=5)
        if link.connections != 1 or any(root.glob("llama-probe-key-*")):
            raise RuntimeError("stalled-worker attempt retried or left its ephemeral HTTP key")
        print(json.dumps({"schema": 1, "transport": "real_openssh_live_worker_frozen",
                          "after_first_buffered_text": True, "stdout_bytes": len(output),
                          "ssh_connections": link.connections, "elapsed_after_freeze_ms": elapsed_ms,
                          "remote_cleanup_receipt": True, "worker_pidfd_exit": True,
                          "all_rpc_ports_closed": True}))
        print("PASS: frozen RPC worker timed out on text progress with SSH live and direct worker reap confirmed")
