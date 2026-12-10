"""Offline behavior checks for strict route and measurement receipts."""
import copy
import json
import tempfile
from pathlib import Path
import unittest

from f23_route_campaign import (
    CampaignError, check_route_row, check_scope, decode, digest, iperf_report,
    link_delta, rpc_report, small,
)

CONFIG = {
    "source": "192.168.10.1", "peer": "192.168.10.2", "scope": "private_route",
    "interface": "enp1s0", "iperf_port": 5201, "seconds": 2, "iperf_version": "3.22.1",
}


def iperf_fixture():
    return {
        "start": {
            "version": "iperf 3.22.1",
            "connected": [{"local_host": "192.168.10.1", "remote_host": "192.168.10.2", "remote_port": 5201}],
            "test_start": {"protocol": "TCP", "num_streams": 1, "reverse": 0, "duration": 2},
        },
        "end": {"sum_sent": {"seconds": 2.1, "retransmits": 42},
                "sum_received": {"seconds": 2.1, "bytes": 100000000, "bits_per_second": 380952380},
                "streams": [{"sender": {"mean_rtt": 123}}]},
    }


class TestCampaign(unittest.TestCase):
    def test_strict_scope(self):
        check_scope(CONFIG)
        for opts in ({"peer": "8.8.8.8"}, {"peer": "192.0.2.1"}, {"peer": "192.168.10.1"},
                     {"source": "127.0.0.1"}, {"source": "fda0::1"}, {"scope": "loopback_fixture"}):
            with self.subTest(opts=opts), self.assertRaises(CampaignError):
                check_scope({**CONFIG, **opts})
        check_scope({**CONFIG, "scope": "loopback_fixture", "interface": "lo",
                     "source": "127.0.0.1", "peer": "127.0.0.1"})

    def test_route_requires_exact_address_interface_and_route_class(self):
        row = {"dev": "enp1s0", "dst": "192.168.10.2", "from": "192.168.10.1"}
        self.assertIsNone(check_route_row(row, CONFIG))
        for opts in ({"dev": "lo"}, {"from": "192.168.10.3"}, {"dst": "192.168.10.3"},
                     {"type": "blackhole"}, {"gateway": "1.1.1.1"}):
            with self.subTest(opts=opts), self.assertRaises(CampaignError):
                check_route_row({**row, **opts}, CONFIG)

    def test_link_deltas_reject_counters_reset_or_changed_identity(self):
        before = {"identity": [3, 1500, None], "rx": 1, "tx": 500}
        self.assertEqual(link_delta(before, {**before, "rx": 4, "tx": 550}), {"rx": 3, "tx": 50})
        for row in ({**before, "tx": 499}, {**before, "identity": [3, 1492, None]}):
            with self.assertRaises(CampaignError):
                link_delta(before, row)

    def test_iperf_receiver_is_payload_source_and_rtt_can_be_unknown(self):
        fixture = iperf_fixture()
        self.assertEqual(iperf_report(json.dumps(fixture), CONFIG, False), {
            "receiver_bits_per_second": 380952380, "receiver_payload_bytes": 100000000,
            "sender_retransmits": 42, "sender_mean_tcp_rtt_us": 123,
        })
        fixture["start"]["test_start"]["reverse"] = 1
        del fixture["end"]["streams"][0]["sender"]["mean_rtt"]
        del fixture["end"]["sum_sent"]["retransmits"]
        result = iperf_report(json.dumps(fixture), CONFIG, True)
        self.assertIsNone(result["sender_mean_tcp_rtt_us"])
        self.assertIsNone(result["sender_retransmits"])

    def test_iperf_rejects_mismatches_and_partial_results(self):
        for path, value in ((("start", "version"), "iperf 3.15"),
                            (("start", "connected", 0, "remote_port"), 5202),
                            (("start", "test_start", "num_streams"), 4),
                            (("start", "test_start", "reverse"), 1),
                            (("end", "sum_received", "seconds"), .2),
                            (("end", "sum_received", "bits_per_second"), float("inf"))):
            fixture = copy.deepcopy(iperf_fixture())
            cursor = fixture
            for key in path[:-1]:
                cursor = cursor[key]
            cursor[path[-1]] = value
            with self.subTest(path=path), self.assertRaises(CampaignError):
                iperf_report(json.dumps(fixture), CONFIG, False)

    def test_rpc_requires_receipt_and_suppresses_generated_text(self):
        phases = {"prompt_tokens": 9, "completion_tokens": 3, "first_visible_ms": 1,
                  "prefill_ms": .5, "decode_ms": 2}
        data = {"measurement": "coordinator_loopback_payload_not_wire_bytes", "relay_profile": "baseline",
                "ssh_source_binding_requested": True, "generation_phases": phases, "load_ms": 1,
                "generation_wall_ms": 2, "generation_request_bytes": 50, "generation_response_bytes": 11}
        compare = {"comparison": "exact_text_not_numerical_parity", "same_text": True,
                   "local_phases": phases, "local_generation_ms": 2}
        metrics = "\n".join(map(json.dumps, (data, compare))).encode()
        receipt = b"\ndistributed_lab_complete local_layers=4 remote_layers=4 output_device=RPC0 remote_cleanup=direct_child_reaped"
        conf = {"local_layers": 4, "repeating_layers": 8, "max_output": 32, "ssh": {}}
        output = b'{"type":"text","content":"fixture-secret"}\n{"type":"done"}'
        workload, _, sample = rpc_report(output, metrics + receipt, "baseline", conf)
        self.assertEqual(workload, (9, 3))
        self.assertNotIn("fixture-secret", json.dumps(sample))
        with self.assertRaises(CampaignError):
            rpc_report(output, metrics, "baseline", conf)
        with self.assertRaises(CampaignError):
            rpc_report(output.splitlines()[0], metrics + receipt, "baseline", conf)

    def test_duplicate_fields_and_mismatched_hash_fail_closed(self):
        with self.assertRaises(CampaignError):
            decode('{"a":1,"a":2}', "fixture")
        with tempfile.TemporaryDirectory() as tmp:
            file = Path(tmp).resolve() / "data"
            file.write_bytes(b"fixture")
            file.chmod(0o600)
            self.assertEqual(small(file, 32, private=True, expected=digest(b"fixture")), b"fixture")
            with self.assertRaises(CampaignError):
                small(file, 32, private=True, expected=digest(b"wrong"))


if __name__ == "__main__":
    unittest.main()
