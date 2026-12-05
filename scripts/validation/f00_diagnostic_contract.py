"""Independent Linux kernel and protobuf fixture observations; not Rust tests."""
import os
import socket
import struct
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path


@unittest.skipUnless(hasattr(socket, 'SO_PEERCRED'), 'Linux SO_PEERCRED required')
class LinuxCredentials(unittest.TestCase):
    def test_self_socket_pair(self):
        a, b = socket.socketpair()
        with a, b:
            _, uid, _ = struct.unpack('3i', a.getsockopt(socket.SOL_SOCKET, socket.SO_PEERCRED, 12))
            self.assertEqual(uid, os.geteuid())

    def test_private_socket_same_uid_and_occupied_path(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / 'diagnostic-v1.sock'
            with socket.socket(socket.AF_UNIX) as server, socket.socket(socket.AF_UNIX) as client:
                server.bind(str(path))
                path.chmod(0o600)
                server.listen(1)
                client.connect(str(path))
                accepted, _ = server.accept()
                with accepted:
                    for stream in (accepted, client):
                        _, uid, _ = struct.unpack('3i', stream.getsockopt(socket.SOL_SOCKET, socket.SO_PEERCRED, 12))
                        self.assertEqual(uid, os.geteuid())
                with socket.socket(socket.AF_UNIX) as other:
                    with self.assertRaises(OSError):
                        other.bind(str(path))
                self.assertEqual(path.stat().st_mode & 0o777, 0o600)

    @unittest.skipUnless(hasattr(os, 'geteuid') and os.geteuid() == 0, 'isolated root test only')
    def test_distinct_uid_is_observable(self):
        # Temporary local socket, deliberately accessible for this kernel-only test.
        # Child drops privileges; no OS account or permissions outside fixture altered.
        with tempfile.TemporaryDirectory() as directory:
            os.chmod(directory, 0o755)
            path = Path(directory) / 'test.sock'
            with socket.socket(socket.AF_UNIX) as server:
                server.bind(str(path))
                path.chmod(0o666)
                server.listen(1)
                server.settimeout(3)
                child = subprocess.Popen(
                    [sys.executable, '-c', 'import socket,sys; s=socket.socket(socket.AF_UNIX); s.connect(sys.argv[1]); s.close()', str(path)],
                    user=65534, group=65534, extra_groups=[], cwd='/tmp')
                try:
                    peer, _ = server.accept()
                    with peer:
                        _, uid, _ = struct.unpack('3i', peer.getsockopt(socket.SOL_SOCKET, socket.SO_PEERCRED, 12))
                        self.assertEqual(uid, 65534)
                        self.assertNotEqual(uid, os.geteuid())
                finally:
                    try:
                        self.assertEqual(child.wait(timeout=3), 0)
                    except subprocess.TimeoutExpired:
                        child.kill()
                        child.wait()
                        raise



class WireFixture(unittest.TestCase):
    def test_reference_protobuf_hello(self):
        # Independent descriptor for this tiny subset. No protoc/build dependency.
        try:
            from google.protobuf import descriptor_pb2, descriptor_pool, message_factory
        except ImportError:
            self.skipTest('optional Python protobuf reference library unavailable')
        desc = descriptor_pb2.FileDescriptorProto(name='diagnostic_reference.proto', syntax='proto3')
        enum = desc.enum_type.add(name='Operation')
        for name, value in [('UNSPECIFIED', 0), ('PING', 1), ('STATUS', 2)]:
            enum.value.add(name=name, number=value)
        msg = desc.message_type.add(name='ClientHello')
        msg.field.add(name='major', number=1, type=13, label=1)
        msg.field.add(name='minor', number=2, type=13, label=1)
        msg.field.add(name='capabilities', number=3, type=14, type_name='.Operation', label=3)
        pool = descriptor_pool.DescriptorPool()
        pool.Add(desc)
        hello = message_factory.GetMessageClass(pool.FindMessageTypeByName('ClientHello'))
        payload = hello(major=1, minor=3, capabilities=[1, 2, 99]).SerializeToString()
        self.assertEqual(payload, bytes([8, 1, 16, 3, 26, 3, 1, 2, 99]))
        self.assertEqual(struct.pack('>I', len(payload)) + payload, bytes([0, 0, 0, 9, 8, 1, 16, 3, 26, 3, 1, 2, 99]))
        self.assertEqual(hello.FromString(payload).capabilities, [1, 2, 99])


if __name__ == '__main__':
    unittest.main(verbosity=2)
