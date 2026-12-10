"""Controlled cut or silent loss of the fixture's encrypted OpenSSH connection."""
from contextlib import contextmanager, suppress
import json
import os
import selectors
import socket
import subprocess
import threading
import time

from f20_real_two_process_fixture import confirm_ports_closed, prepare_case, private_file

FIRST_TEXT = b"rpc_first_text_buffered_v1\n"


class OneLink:
    def __init__(self, backend, worker_port):
        self.backend = backend
        listener = socket.create_server(("127.0.0.1", 0), backlog=4)
        if listener.getsockname()[1] == worker_port:
            with listener:
                listener = socket.create_server(("127.0.0.1", 0), backlog=4)
        self.listener = listener
        self.listener.settimeout(.1)
        self.port = self.listener.getsockname()[1]
        self.stop = threading.Event()
        self.muted = threading.Event()
        self.discarded = [0, 0]
        self.lock = threading.Lock()
        self.sockets = None
        self.threads = []
        self.connections = 0
        self.error = None
        self.acceptor = threading.Thread(target=self.accept, daemon=True)

    def cut(self):
        with self.lock:
            if self.sockets is None:
                raise RuntimeError("no live encrypted fixture connection to interrupt")
            for endpoint in self.sockets:
                with suppress(OSError):
                    endpoint.shutdown(socket.SHUT_RDWR)

    def mute(self):
        with self.lock:
            if self.sockets is None:
                raise RuntimeError("no live encrypted fixture connection to mute")
            self.muted.set()

    def relay(self, source, target, direction):
        try:
            while data := source.recv(32768):
                if self.muted.is_set():
                    self.discarded[direction] += len(data)
                else:
                    target.sendall(data)
        except OSError:
            # Expected after the fixture's explicit shutdown.
            pass
        finally:
            # Silent mode deliberately withholds even a FIN from the opposite
            # peer. It really retains both sockets until the fixture heals.
            if not self.muted.is_set():
                with suppress(OSError):
                    target.shutdown(socket.SHUT_WR)

    def accept(self):
        try:
            while not self.stop.is_set():
                try:
                    client, addr = self.listener.accept()
                except TimeoutError:
                    continue
                self.connections += 1
                if self.connections != 1 or addr[0] != "127.0.0.1":
                    client.close()
                    continue
                try:
                    server = socket.create_connection(("127.0.0.1", self.backend), timeout=3)
                except OSError:
                    client.close()
                    raise
                server.settimeout(None)
                with self.lock:
                    self.sockets = (client, server)
                for side, (source, target) in enumerate([(client, server), (server, client)]):
                    thread = threading.Thread(target=self.relay, args=(source, target, side), daemon=True)
                    self.threads.append(thread)
                    thread.start()
        except OSError as error:
            if not self.stop.is_set():
                self.error = error

    def close(self):
        self.stop.set()
        if self.sockets is not None:
            self.cut()
        self.acceptor.join(timeout=4)
        if self.sockets is not None:
            for endpoint in self.sockets:
                with suppress(OSError):
                    endpoint.shutdown(socket.SHUT_RDWR)
                endpoint.close()
        self.listener.close()
        for thread in self.threads:
            thread.join(timeout=1)
        if self.acceptor.is_alive() or any(thread.is_alive() for thread in self.threads) or self.error:
            raise RuntimeError(f"encrypted loopback relay did not stop cleanly: {self.error}")


@contextmanager
def cuttable(backend, worker_port):
    link = OneLink(backend, worker_port)
    link.acceptor.start()
    try:
        yield link
    finally:
        link.close()


def until_progress(pipe, seconds):
    observed = bytearray()
    until = time.monotonic() + seconds
    with selectors.DefaultSelector() as selector:
        selector.register(pipe, selectors.EVENT_READ)
        while time.monotonic() < until:
            if not selector.select(timeout=max(0, until - time.monotonic())):
                break
            part = os.read(pipe.fileno(), 4096)
            if not part:
                break
            observed.extend(part)
            if FIRST_TEXT in observed:
                if b"stream_complete" in observed:
                    raise RuntimeError("generation finished before the deliberate interruption")
                return bytes(observed)
            if len(observed) > 65536:
                raise RuntimeError("unexpected progress metadata output")
    raise RuntimeError(f"missing progress before OpenSSH fault: {observed.decode(errors='replace')}")


def verify_interruption(root, args, peer, host_key, silent=False, liveness="standard"):
    with cuttable(peer["ssh_port"], peer["worker_port"]) as link:
        known = root / "fault_known_hosts"
        private_file(known, f"[127.0.0.1]:{link.port} {host_key}\n")
        via_link = {**peer, "ssh_port": link.port, "known_hosts": str(known), "liveness": liveness}
        review, ports = prepare_case(root, args, blocker=False, ssh=via_link, max_output=32)
        command = [args.runner, "rpc-chat", review, "--confirm-isolated-lab"]
        with subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                              stderr=subprocess.PIPE, bufsize=0) as coord:
            try:
                coord.stdin.write(b"ab")
                coord.stdin.close()
                coord.stdin = None
                before = until_progress(coord.stderr, 30)
                cut_at = time.monotonic()
                if silent:
                    link.mute()
                else:
                    link.cut()
                output, after = coord.communicate(timeout=18)
            finally:
                if coord.poll() is None:
                    coord.terminate()
                    try:
                        coord.wait(timeout=4)
                    except subprocess.TimeoutExpired:
                        coord.kill()
                        coord.wait(timeout=4)
            elapsed_ms = round((time.monotonic() - cut_at) * 1000)
            diagnostic = before + after
            if (coord.returncode == 0 or output or b"distributed_lab_complete" in diagnostic
                or b'"status":"stream_complete"' in diagnostic):
                raise RuntimeError("interrupted generation published output or claimed completion")
            if b"remote worker cleanup remains unconfirmed" not in diagnostic:
                raise RuntimeError(f"interruption lost cleanup uncertainty: {diagnostic.decode(errors='replace')}")
            why = (b"authenticated forwarding ended", b"RPC payload monitor stopped",
                   b"stream transport interrupted", b"runtime rejected chat request")
            if not any(reason in diagnostic for reason in why):
                raise RuntimeError(f"interruption lost its transport failure: {diagnostic.decode(errors='replace')}")
        after_timeout_listener = None
        if silent:
            # Distinguish OpenSSH's encrypted liveness check from the 15 s
            # overall generation deadline or a propagated TCP disconnect.
            if (b"authenticated forwarding ended" not in diagnostic or elapsed_ms >= 14000
                or elapsed_ms < 900 or link.discarded[0] == 0):
                raise RuntimeError(f"silent tunnel did not expire via SSH liveness: {diagnostic.decode(errors='replace')}")
            with socket.create_connection(("127.0.0.1", peer["worker_port"]), timeout=.5):
                after_timeout_listener = True
            # Only now release the deliberately stranded sshd side.
            link.cut()
        confirm_ports_closed(ports, wait_seconds=5)
        if any(root.glob("llama-probe-key-*")):
            raise RuntimeError("coordinator's ephemeral HTTP key was not removed")
        # Leave the acceptor live through process exit and port observations,
        # so a second SSH connection after the injected fault is detectable.
        if link.connections != 1:
            raise RuntimeError("coordinator retried automatically after the transport fault")
        print(json.dumps({"schema": 1,
                          "transport": "real_openssh_loopback_mute" if silent else "real_openssh_loopback_cut",
                          "liveness_profile": liveness, "after_first_buffered_text": True,
                          "stdout_bytes": len(output), "ssh_connections": link.connections,
                          "elapsed_after_fault_ms": elapsed_ms, "remote_cleanup_receipt": False,
                          "worker_listener_still_open_at_client_timeout": after_timeout_listener,
                          "all_rpc_ports_closed_after_fixture_release": True}))
        if silent:
            print(f"PASS: silent OpenSSH {liveness} timed out before generation deadline; worker still listening until fixture release")
        else:
            print("PASS: cut after first buffered text, no output or retry, no confirmed remote receipt")
