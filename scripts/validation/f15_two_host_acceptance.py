"""Run one explicitly authorized, synthetic F15 inference across two Linux hosts."""
import argparse
import hashlib
import json
from pathlib import Path
import re
import subprocess
import sys

FIXTURE_SHA256 = "f554b2076a04eb9c008d484d6302cc0595ba2cadb59d81eea83fd3e8f65a1571"


def verified_evidence(payload, args):
    remote = payload["remote"]
    offer = remote["offer"]
    proof = remote["installation_proof"]
    result = remote["result"]
    artifact = json.dumps(
        {key: result[key] for key in ("text", "prompt_tokens", "completion_tokens")},
        ensure_ascii=False, separators=(",", ":"),
    ).encode()
    expected = (
        payload["profile"] == args.agent
        and payload["revision"] == args.revision
        and offer["version"] == 1
        and re.fullmatch(r"[a-f0-9]{64}", offer["attempt"])
        and offer["endpoint"] == args.endpoint
        and offer["executable_sha256"] == args.bridge_sha256
        and offer["model_sha256"] == FIXTURE_SHA256
        and offer["prompt_sha256"] == hashlib.sha256(b"hello").hexdigest()
        and offer["require_distinct_host"] is True
        and offer["tokens"] == 8
        and re.fullmatch(r"[a-f0-9]{64}", proof)
        and remote["status"] == "complete"
        and result == {"text": "aaa", "prompt_tokens": 5, "completion_tokens": 3}
        and remote["result_sha256"] == hashlib.sha256(artifact).hexdigest()
    )
    if not expected:
        raise ValueError("the receipt does not match the authorized synthetic test")
    return {
        "test": "f15-two-host-ssh",
        "status": "pass_distinct_installations",
        "attempt": offer["attempt"],
        "endpoint": offer["endpoint"],
        "model_sha256": offer["model_sha256"],
        "bridge_sha256": offer["executable_sha256"],
        "result_sha256": remote["result_sha256"],
        "prompt_tokens": 5,
        "completion_tokens": 3,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--daemon", required=True, type=Path)
    parser.add_argument("--instance", required=True, type=Path)
    parser.add_argument("--chat", required=True)
    parser.add_argument("--catalog", required=True, type=Path)
    parser.add_argument("--revision", required=True, type=int)
    parser.add_argument("--agent", required=True)
    parser.add_argument("--host", required=True)
    parser.add_argument("--port", type=int, default=22)
    parser.add_argument("--user", required=True)
    parser.add_argument("--known-hosts", required=True, type=Path)
    parser.add_argument("--identity", required=True, type=Path)
    parser.add_argument("--endpoint", required=True)
    parser.add_argument("--bridge-sha256", required=True)
    parser.add_argument("--confirm-authorized-node", action="store_true", required=True)
    args = parser.parse_args()
    prefix = [str(args.daemon.resolve(strict=True)), "subagents", str(args.instance),
              args.chat, str(args.catalog)]
    listing = subprocess.run([*prefix, "list"], capture_output=True, timeout=10)
    if listing.returncode:
        sys.stderr.write(listing.stderr.decode(errors="replace"))
        return listing.returncode
    catalog = json.loads(listing.stdout)
    profiles = [p for p in catalog["profiles"] if p["id"] == args.agent]
    if catalog["revision"] != args.revision or len(profiles) != 1:
        raise ValueError("the saved synthetic test profile or revision does not match")
    pin = profiles[0]["local_model"]
    if re.fullmatch(r"gguf-v1:[a-f0-9]{64}:" + FIXTURE_SHA256, pin) is None:
        raise ValueError("refusing to run a non-fixture model in this acceptance test")

    command = [
        *prefix, "run-remote", str(args.revision), args.agent, args.host, str(args.port),
        args.user, str(args.known_hosts), str(args.identity), args.endpoint,
        args.bridge_sha256, "8", "--confirm-remote", "--require-distinct-host",
    ]
    completed = subprocess.run(command, input=b"hello\n", capture_output=True, timeout=65)
    if completed.returncode:
        sys.stderr.write(completed.stderr.decode(errors="replace"))
        return completed.returncode
    print(json.dumps(verified_evidence(json.loads(completed.stdout), args), indent=2))
    return 0


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except (OSError, ValueError, KeyError, TypeError, subprocess.TimeoutExpired) as error:
        print(f"F15 acceptance not verified: {error}", file=sys.stderr)
        raise SystemExit(1)
