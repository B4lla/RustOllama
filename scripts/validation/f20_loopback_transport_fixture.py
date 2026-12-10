"""Test adapter only: uses no SSH connection, key or external address."""
import shlex
import socket
import subprocess
import sys
import threading


def copy(source, destination):
    try:
        while chunk := source.recv(32768):
            destination.sendall(chunk)
    except OSError:
        pass
    finally:
        try:
            destination.shutdown(socket.SHUT_WR)
        except OSError:
            pass


def relay(client, port):
    try:
        with client, socket.create_connection(("127.0.0.1", port), timeout=10) as worker:
            client.settimeout(None)
            worker.settimeout(None)
            outbound = threading.Thread(target=copy, args=(client, worker), daemon=True)
            outbound.start()
            copy(worker, client)
            outbound.join(timeout=3)
    except OSError:
        pass


def main():
    args = sys.argv[1:]
    forward = args[args.index("-L") + 1].split(":")
    if len(forward) != 4 or forward[0] != "127.0.0.1" or forward[2] != "127.0.0.1":
        raise SystemExit("fixture accepts loopback forwards only")
    if args[-2] != "fixture@192.168.10.20":
        raise SystemExit("fixture requires its placeholder identity")
    front, back = int(forward[1]), int(forward[3])
    command = shlex.split(args[-1])
    if len(command) != 5 or command[0] != "exec" or command[2] != "rpc-worker-managed" \
            or command[4] != "--confirm-isolated-lab":
        raise SystemExit("fixture requires the pinned worker control shape")
    with socket.create_server(("127.0.0.1", front)) as listener:
        listener.settimeout(.1)
        with subprocess.Popen(command[1:], stdin=sys.stdin, stdout=sys.stdout, stderr=sys.stderr) as child:
            try:
                while child.poll() is None:
                    try:
                        client, _ = listener.accept()
                    except TimeoutError:
                        continue
                    threading.Thread(target=relay, args=(client, back), daemon=True).start()
            finally:
                if child.poll() is None:
                    child.terminate()
            return child.wait()


if __name__ == "__main__":
    raise SystemExit(main())
