"""Validate the shared synthetic fixture structure, not the Rust classifier."""
import json
from pathlib import Path
import sys

path = Path(__file__).resolve().parents[2] / 'crates/provider-gateway/tests/fixtures/codex-envelopes.jsonl'
raw = path.read_bytes()
assert raw.endswith(b'\n')
frames = [json.loads(line) for line in raw.splitlines()]
assert len(frames) == 6
assert frames[0]['id'] == 1 and 'result' in frames[0] and 'method' not in frames[0]
assert frames[1]['id'] == 2 and 'error' in frames[1] and 'result' not in frames[1]
assert frames[2]['method'] == 'item/agentMessage/delta' and 'id' not in frames[2]
assert frames[3]['method'] == 'turn/completed' and frames[3]['params']['turn']['status'] == 'interrupted'
assert frames[4]['id'] == 'secret-canary' and frames[4]['method'] == 'secret-canary'
assert frames[5]['method'] == 'secret-canary' and 'id' not in frames[5]
assert all(len(line) < 256 * 1024 for line in raw.splitlines())
print(f'PASS six synthetic NDJSON fixture frames, expected structural fields and canaries; Python {sys.version.split()[0]}')
print('No Rust executed. No live Codex, wire-schema, auth, redaction or security verification.')
