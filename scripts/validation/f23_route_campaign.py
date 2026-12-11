"""Opt-in Linux lab: measure an exact private route, then real RPC profiles.

No listener setup, discovery, network changes, production flags or fallback.
Approved binaries and a dedicated iperf server must already be in place.
"""
import argparse
from contextlib import suppress
from datetime import datetime, timezone
import hashlib
import ipaddress
import json
import math
import os
from pathlib import Path
import re
import selectors
import signal
import stat
import statistics
import subprocess
import tempfile
import time

SCHEMA = 1
MAX_LOG = 512 * 1024
PROFILES = ("baseline", "low_latency", "bulk")
PRIVATE = tuple(ipaddress.ip_network(block) for block in ("10.0.0.0/8", "172.16.0.0/12", "192.168.0.0/16"))
CONFIG = set("schema label scope source peer interface iperf_port iperf_version seconds rounds profiles ip iperf3 runner coordinator prompt".split())


class CampaignError(Exception):
    pass


def require(condition, reason):
    if not condition:
        raise CampaignError(reason)


def number(value, lower, upper, label):
    require(type(value) is int and lower <= value <= upper, f"invalid {label}")
    return value


def scalar(value, label, *, floor=0, cap=1e15):
    require(type(value) in (float, int) and math.isfinite(value) and floor <= value <= cap,
            f"invalid {label}")
    return value


def shape(obj, fields, label):
    require(isinstance(obj, dict) and set(obj) == fields, f"invalid {label} fields")
    return obj


def strict_object(pairs):
    result = {}
    for key, value in pairs:
        require(key not in result, "duplicate JSON field")
        result[key] = value
    return result


def decode(raw, label):
    try:
        return json.loads(raw, object_pairs_hook=strict_object)
    except (ValueError, RecursionError) as error:
        raise CampaignError(f"invalid {label} JSON") from error


def checksum(value):
    require(isinstance(value, str) and re.fullmatch(r"[a-f0-9]{64}", value) and value != "0" * 64,
            "a reviewed lowercase SHA-256 is required")
    return value


def digest(raw):
    return hashlib.sha256(raw).hexdigest()


def path_file(value, limit, *, private, executable=False):
    require(isinstance(value, (str, Path)), "invalid file selector")
    p = Path(value)
    require(p.is_absolute() and ".." not in p.parts, "an exact absolute file selector is required")
    require(p.resolve(strict=True) == p, "symlink or noncanonical file path rejected")
    info = p.stat()
    require(stat.S_ISREG(info.st_mode) and 0 < info.st_size <= limit, "invalid file type or size")
    require(not info.st_mode & (0o077 if private else 0o022), "file permissions are too broad")
    if executable:
        require(os.access(p, os.X_OK), "reviewed tool is not executable")
    return p


def small(value, limit, *, private, expected=None):
    p = path_file(value, limit, private=private)
    with p.open("rb") as file:
        raw = file.read(limit + 1)
    require(0 < len(raw) <= limit, "file changed while reading")
    if expected is not None:
        require(digest(raw) == checksum(expected), "reviewed file SHA-256 mismatch")
    return raw


def tool(spec):
    shape(spec, {"path", "sha256"}, "tool")
    p = path_file(spec["path"], 256 << 20, private=False, executable=True)
    with p.open("rb") as file:
        actual = hashlib.file_digest(file, "sha256").hexdigest()
    require(actual == checksum(spec["sha256"]), "reviewed executable SHA-256 mismatch")
    return p


def data(spec, limit):
    shape(spec, {"path", "sha256"}, "input")
    return small(spec["path"], limit, private=True, expected=spec["sha256"])


def endpoint(value):
    require(isinstance(value, str), "explicit IPv4 required")
    try:
        ip = ipaddress.IPv4Address(value)
    except ipaddress.AddressValueError as error:
        raise CampaignError("explicit IPv4 required") from error
    require(str(ip) == value, "canonical IPv4 required")
    return ip


def check_scope(config):
    a, b = endpoint(config["source"]), endpoint(config["peer"])
    if config["scope"] == "loopback_fixture":
        require(str(a) == str(b) == "127.0.0.1" and config["interface"] == "lo",
                "loopback fixture must stay on the local interface")
    else:
        require(config["scope"] == "private_route" and a != b and
                all(any(v in net for net in PRIVATE) for v in (a, b)),
                "physical campaign requires distinct, explicitly reviewed RFC1918 addresses")


def invoke(exe, args, wait, *, stdin=None, grace=1):
    """Bound even a faulty tool's output. No shell/effective credential inheritance."""
    env = {"LC_ALL": "C", "PATH": "/usr/bin:/bin"}
    with tempfile.TemporaryFile() as input_file:
        if stdin is not None:
            input_file.write(stdin)
            input_file.seek(0)
        with subprocess.Popen([exe, *args], env=env, stdin=input_file,
                              stdout=subprocess.PIPE, stderr=subprocess.PIPE) as child:
            with selectors.DefaultSelector() as selector:
                streams = [bytearray(), bytearray()]
                for i, pipe in enumerate((child.stdout, child.stderr)):
                    selector.register(pipe, selectors.EVENT_READ, i)
                until = time.monotonic() + wait
                try:
                    while selector.get_map():
                        remaining = until - time.monotonic()
                        require(remaining > 0, "reviewed command deadline expired")
                        for event, _ in selector.select(remaining):
                            buf = os.read(event.fd, 16384)
                            if not buf:
                                selector.unregister(event.fileobj)
                                continue
                            out = streams[event.data]
                            require(len(out) + len(buf) <= MAX_LOG, "reviewed command exceeded its output bound")
                            out.extend(buf)
                    require(child.wait(timeout=max(.001, until - time.monotonic())) == 0,
                            "reviewed command failed; no campaign report was emitted")
                except BaseException:
                    if child.poll() is None:
                        with suppress(ProcessLookupError):
                            child.send_signal(signal.SIGINT)
                        try:
                            child.wait(timeout=grace)
                        except subprocess.TimeoutExpired:
                            with suppress(ProcessLookupError):
                                child.kill()
                            child.wait(timeout=2)
                    raise
    return bytes(streams[0]), bytes(streams[1])


def ip_rows(tool_path, *args):
    out, _ = invoke(tool_path, list(args), 4)
    rows = decode(out, "iproute2")
    require(isinstance(rows, list) and len(rows) == 1 and isinstance(rows[0], dict),
            "route or interface observation was ambiguous")
    return rows[0]


def check_route_row(row, config):
    require(row.get("dev") == config["interface"] and row.get("dst") == config["peer"] and
            row.get("from", row.get("prefsrc")) == config["source"] and
            row.get("type", "unicast") in ({"local"} if config["scope"] == "loopback_fixture" else {"unicast"}),
            "observed route did not match the reviewed source, peer and interface")
    if "gateway" in row:
        gateway = endpoint(row["gateway"])
        require(any(gateway in net for net in PRIVATE), "nonprivate observed gateway")
    return row.get("gateway")


def read_link(ip, config, ssh_port):
    address = ip_rows(ip, "-j", "addr", "show", "dev", config["interface"])
    require(address.get("ifname") == config["interface"] and
            any(r.get("family") == "inet" and r.get("local") == config["source"]
                for r in address.get("addr_info", [])),
            "reviewed source is not assigned to the interface")
    gateways = []
    for port in (config["iperf_port"], ssh_port):
        route = ip_rows(ip, "-j", "route", "get", config["peer"],
                        "from", config["source"], "ipproto", "tcp", "dport", str(port))
        gateways.append(check_route_row(route, config))
    require(gateways[0] == gateways[1], "SSH and iperf do not use the same observed route")
    row = ip_rows(ip, "-j", "-s", "link", "show", "dev", config["interface"])
    require(row.get("ifname") == config["interface"] and row.get("ifindex") == address.get("ifindex"),
            "interface identity changed")
    counters = row.get("stats64", row.get("stats"))
    require(isinstance(counters, dict), "interface byte counters are unavailable")
    return {
        "identity": [number(row["ifindex"], 1, 2**31 - 1, "ifindex"),
                     number(row["mtu"], 576, 2**31 - 1, "MTU"), gateways[0]],
        "rx": number(counters["rx"]["bytes"], 0, 2**64 - 1, "RX counter"),
        "tx": number(counters["tx"]["bytes"], 0, 2**64 - 1, "TX counter"),
    }


def link_delta(before, after):
    require(before["identity"] == after["identity"], "route, interface identity or MTU changed during a sample")
    require(after["rx"] >= before["rx"] and after["tx"] >= before["tx"], "interface counters reset")
    return {"rx": after["rx"] - before["rx"], "tx": after["tx"] - before["tx"]}


def iperf_report(raw, config, reverse):
    report = decode(raw, "iperf3")
    require("error" not in report, "iperf3 reported an error")
    start = report["start"]
    require(start["version"] == f'iperf {config["iperf_version"]}', "unreviewed iperf3 report version")
    connection = start["connected"]
    require(len(connection) == 1 and connection[0]["local_host"] == config["source"] and
            connection[0]["remote_host"] == config["peer"] and
            connection[0]["remote_port"] == config["iperf_port"], "iperf3 endpoints were not the reviewed tuple")
    workload = start["test_start"]
    require(workload["protocol"] == "TCP" and workload["num_streams"] == 1 and
            workload["reverse"] == int(reverse) and workload["duration"] == config["seconds"],
            "unexpected iperf3 workload")
    final = report["end"]
    require(len(final["streams"]) == 1, "iperf3 did not report one stream")
    sent, received, sender = final["sum_sent"], final["sum_received"], final["streams"][0]["sender"]
    seconds = config["seconds"]
    scalar(sent["seconds"], "sender duration", floor=seconds * .75, cap=seconds + 15)
    scalar(received["seconds"], "receiver duration", floor=seconds * .75, cap=seconds + 15)
    return {
        "receiver_bits_per_second": scalar(received["bits_per_second"], "receiver throughput", floor=1),
        "receiver_payload_bytes": number(received["bytes"], 1, 2**63 - 1, "receiver bytes"),
        "sender_retransmits": number(sent["retransmits"], 0, 2**31 - 1, "sender retransmits")
        if "retransmits" in sent else None,
        "sender_mean_tcp_rtt_us": number(sender["mean_rtt"], 1, 60_000_000, "sender RTT")
        if sender.get("mean_rtt") else None,
    }


def rpc_report(out, err, profile, manifest):
    events = [decode(line, "RPC output") for line in out.splitlines()]
    require(bool(events) and events[-1].get("type") == "done", "incomplete RPC output")
    text = "".join(e["content"] for e in events if e.get("type") == "text")
    require(bool(text), "RPC yielded no text")
    lines = err.splitlines()
    reports = [decode(line, "RPC metrics") for line in lines if line.startswith(b"{")]
    readings = [r for r in reports if r.get("measurement") == "coordinator_loopback_payload_not_wire_bytes"]
    comparisons = [r for r in reports if r.get("comparison") == "exact_text_not_numerical_parity"]
    require(len(readings) == len(comparisons) == 1, "ambiguous RPC metrics or baseline comparison")
    sample, comparison = readings[0], comparisons[0]
    require(sample["relay_profile"] == profile and comparison["same_text"] is True,
            "RPC profile or text did not match its baseline")
    require(sample["ssh_source_binding_requested"] is (not manifest["ssh"].get("loopback_fixture", False)),
            "RPC source bind was not the reviewed mode")
    require(any(line.startswith(
        f'distributed_lab_complete local_layers={manifest["local_layers"]} remote_layers={manifest["repeating_layers"] - manifest["local_layers"]} '.encode()
    ) and line.endswith(b"remote_cleanup=direct_child_reaped") for line in lines),
            "placement or managed worker cleanup receipt was absent")
    flow, local = sample["generation_phases"], comparison["local_phases"]
    workload = (number(flow["prompt_tokens"], 1, 32768, "prompt tokens"),
                number(flow["completion_tokens"], 1, manifest["max_output"], "completion tokens"))
    require(workload == (local["prompt_tokens"], local["completion_tokens"]), "baseline token work differs")
    values = {k: scalar(flow[k], k) for k in ("first_visible_ms", "prefill_ms", "decode_ms")}
    for k in ("load_ms", "generation_wall_ms", "generation_request_bytes", "generation_response_bytes"):
        values[k] = scalar(sample[k], k, floor=1 if k.endswith("_bytes") else 0)
    values["local_generation_ms"] = scalar(comparison["local_generation_ms"], "local generation")
    return workload, digest(text.encode("utf-8")), values


def campaign(manifest_file, manifest_sha):
    config = shape(decode(small(manifest_file, 16384, private=True, expected=manifest_sha), "campaign"),
                   CONFIG, "campaign")
    number(config["schema"], SCHEMA, SCHEMA, "campaign schema")
    require(re.fullmatch(r"[A-Za-z0-9_-]{1,48}", config["label"]) and
            re.fullmatch(r"[A-Za-z0-9_.-]{1,15}", config["interface"]), "invalid link labels")
    check_scope(config)
    number(config["iperf_port"], 1024, 65535, "iperf port")
    number(config["seconds"], 2, 10, "sample duration")
    number(config["rounds"], 2, 5, "rounds")
    profiles = config["profiles"]
    require(isinstance(profiles, list) and 1 <= len(profiles) <= 3 and
            all(p in PROFILES for p in profiles) and len(set(profiles)) == len(profiles)
            and profiles[0] == "baseline", "include baseline first and only reviewed profiles")
    require(re.fullmatch(r"[0-9]+\.[0-9]+(?:\.[0-9]+)?", config["iperf_version"]), "exact iperf version required")
    ip, iperf, runner = [tool(config[name]) for name in ("ip", "iperf3", "runner")]
    version, _ = invoke(iperf, ["--version"], 4)
    require(version.decode().splitlines()[0].split()[:2] == ["iperf", config["iperf_version"]],
            "installed iperf3 does not match the reviewed version")
    prompt = data(config["prompt"], 16384)
    manifest = decode(data(config["coordinator"], 16384), "coordinator")
    ssh = manifest["ssh"]
    port = number(ssh["ssh_port"], 1, 65535, "SSH port")
    loop = config["scope"] == "loopback_fixture"
    require(ssh["host"] == config["peer"] and isinstance(ssh.get("managed_worker"), dict)
            and ssh.get("loopback_fixture", False) is loop and port != config["iperf_port"] and
            ssh.get("source_ipv4") == (None if loop else config["source"]),
            "reviewed coordinator must use the same peer/source and a managed worker")
    generation = number(manifest["generation_seconds"], 1, 600, "generation timeout")
    startup = number(manifest["startup_seconds"], 1, 300, "startup timeout")
    home = Path(manifest["private_dir"])
    require(home.is_absolute() and home.resolve(strict=True) == home and home.is_dir()
            and not home.stat().st_mode & 0o077, "coordinator needs a private ordinary directory")
    initial = read_link(ip, config, port)
    began = datetime.now(timezone.utc)
    campaign_deadline = time.monotonic() + 1800

    def stage_wait(seconds):
        remaining = campaign_deadline - time.monotonic()
        require(remaining > 0, "campaign deadline expired")
        return min(seconds, remaining)

    link_samples = []
    captures = {p: [] for p in profiles}
    witness = None
    with tempfile.TemporaryDirectory(prefix="f23-campaign-", dir=home) as tmp:
        manifest_path = Path(tmp) / "coordinator.json"
        for run in range(config["rounds"]):
            # Link and inference do not run concurrently. Alternate the order
            # to avoid handing a single direction or profile all cold starts.
            for reverse in (False, True) if run % 2 == 0 else (True, False):
                before = read_link(ip, config, port)
                require(before["identity"] == initial["identity"], "observed route changed between samples")
                argv = ["-J", "-c", config["peer"], "-B", config["source"], "-p", str(config["iperf_port"]),
                        "-t", str(config["seconds"]), "-P", "1", "--connect-timeout", "3000"]
                raw, _ = invoke(iperf, argv + (["-R"] if reverse else []), stage_wait(config["seconds"] + 15))
                sample = iperf_report(raw, config, reverse)
                sample.update({"direction": "reverse" if reverse else "forward", "round": run + 1,
                               "interface_total_bytes": link_delta(before, read_link(ip, config, port))})
                link_samples.append(sample)
            for profile in profiles[run % len(profiles):] + profiles[:run % len(profiles)]:
                before = read_link(ip, config, port)
                require(before["identity"] == initial["identity"], "observed route changed between samples")
                written = {**manifest, "relay_profile": profile, "measure_native_phases": True}
                manifest_path.write_text(json.dumps(written), encoding="utf-8")
                manifest_path.chmod(0o600)
                out, err = invoke(runner, ["rpc-compare", manifest_path, "--confirm-isolated-lab"],
                                  stage_wait(2 * (startup + generation) + 35), stdin=prompt, grace=12)
                workload, sha, sample = rpc_report(out, err, profile, written)
                require(witness is None or witness == (workload, sha), "output or token work changed across samples")
                witness = workload, sha
                sample.update({"round": run + 1,
                               "interface_total_bytes": link_delta(before, read_link(ip, config, port))})
                captures[profile].append(sample)
    workload, _ = witness
    return {
        "schema": SCHEMA, "kind": "f23_route_and_rpc_campaign",
        "scope": config["scope"], "label": config["label"], "interface_mtu": initial["identity"][1],
        "started_utc": began.isoformat(), "completed_utc": datetime.now(timezone.utc).isoformat(),
        "iperf_version": config["iperf_version"], "iperf_tcp_streams": 1,
        "coordinator_manifest_sha256": config["coordinator"]["sha256"],
        "runner_sha256": config["runner"]["sha256"],
        "interface_counters_include_other_traffic": True,
        "route_configuration_sha256": manifest_sha,
        "prompt_tokens": workload[0], "completion_tokens": workload[1],
        "exact_text_and_token_parity": True,
        "iperf": {"samples": link_samples, "receiver_median_bits_per_second": {
            direction: statistics.median(s["receiver_bits_per_second"] for s in link_samples if s["direction"] == direction)
            for direction in ("forward", "reverse")
        }},
        "rpc": {"samples": captures, "median": {
            p: {key: statistics.median(s[key] for s in rows)
                for key in ("first_visible_ms", "prefill_ms", "decode_ms", "generation_wall_ms",
                            "generation_request_bytes", "generation_response_bytes", "local_generation_ms")}
            for p, rows in captures.items()
        }},
        "auto_selected_profile": None,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--review", type=Path, required=True)
    parser.add_argument("--sha256", required=True)
    parser.add_argument("--confirm-isolated-lab", action="store_true", required=True)
    args = parser.parse_args()
    os.umask(0o077)
    try:
        report = campaign(args.review, args.sha256)
    except (CampaignError, UnicodeError, OSError, KeyError, TypeError, IndexError, AttributeError,
            OverflowError, subprocess.TimeoutExpired) as error:
        raise SystemExit(f"campaign refused or stopped: {error if isinstance(error, CampaignError) else type(error).__name__}") from None
    print(json.dumps(report, indent=2, allow_nan=False))


if __name__ == "__main__":
    main()
