"""Independent fixture-byte checks; not a Rust, YAML, JSON Schema or MCP test."""
from hashlib import sha256
import json
from pathlib import Path
import sys

ROOT = Path(__file__).resolve().parents[2]
SKILL = ROOT / "crates/agent-core/tests/fixtures/f10/fixture/SKILL.md"
SCHEMA = ROOT / "crates/tool-broker/tests/fixtures/f10-schema.json"


def main():
    skill = SKILL.read_bytes()
    schema = SCHEMA.read_bytes()
    assert sha256(skill).hexdigest() == "0b517a850172f168b2f53c5744b4c24379758ccb2160c19c267832eb5fcd12d9"
    assert sha256(schema).hexdigest() == "fb224ba2f183e4422368b3b48213e4229d06d019f138a8483b3f9cb89b57a78b"
    assert skill.decode("utf-8").split("\n---\n", 1) == [
        "---\nname: fixture\ndescription: Synthetic skill", "# Example\nRead only.\n"
    ]
    assert SKILL.parent.name == "fixture"
    assert json.loads(schema) == {"type": "object", "properties": {}, "additionalProperties": False}
    for blob in (skill, schema):
        assert sha256(blob + b" ").digest() != sha256(blob).digest()
    print(f"PASS fixture bytes and SHA-256: SKILL.md ({len(skill)} bytes), schema ({len(schema)} bytes); Python {sys.version.split()[0]}")
    print("PASS known synthetic frontmatter text, folder name, JSON object and changed-byte digest")
    print("No Rust executed; no validation of Agent Skills YAML, JSON Schema, permissions, tokens or MCP.")


if __name__ == "__main__":
    main()
