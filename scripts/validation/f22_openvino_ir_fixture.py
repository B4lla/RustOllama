"""Generate a small static OpenVINO IR fixture; no dependencies or downloads."""
import argparse
from pathlib import Path
import struct

# Single weighted score: fixed 4-element input, one scalar output.
# Native probe v1 input [-1, -0.875, -0.75, -0.625] yields -1.109375.
XML = """<?xml version="1.0"?>
<net name="F22SyntheticScore" version="11">
    <layers>
        <layer id="0" name="features" type="Parameter" version="opset1">
            <data shape="1,4" element_type="f32" />
            <output><port id="0" precision="FP32"><dim>1</dim><dim>4</dim></port></output>
        </layer>
        <layer id="1" name="weights" type="Const" version="opset1">
            <data element_type="f32" shape="4,1" offset="0" size="16" />
            <output><port id="0" precision="FP32"><dim>4</dim><dim>1</dim></port></output>
        </layer>
        <layer id="2" name="score" type="MatMul" version="opset1">
            <data transpose_a="false" transpose_b="false" />
            <input>
                <port id="0" precision="FP32"><dim>1</dim><dim>4</dim></port>
                <port id="1" precision="FP32"><dim>4</dim><dim>1</dim></port>
            </input>
            <output><port id="2" precision="FP32"><dim>1</dim><dim>1</dim></port></output>
        </layer>
        <layer id="3" name="result" type="Result" version="opset1">
            <input><port id="0" precision="FP32"><dim>1</dim><dim>1</dim></port></input>
        </layer>
    </layers>
    <edges>
        <edge from-layer="0" from-port="0" to-layer="2" to-port="0" />
        <edge from-layer="1" from-port="0" to-layer="2" to-port="1" />
        <edge from-layer="2" from-port="2" to-layer="3" to-port="0" />
    </edges>
</net>
"""


def check_cpu(path):
    with path.open("rb") as source:
        payload = source.read(256 * 1024 + 1)
    if len(payload) > 256 * 1024 or not payload.endswith(b"\n"):
        raise SystemExit("capture exceeds bounds or is incomplete")
    lines = payload.decode("ascii").splitlines()
    if (len(lines) != 9 or not lines[0].startswith("OVP1\tir\t")
            or lines[1].split("\t")[:4] != ["S", "CPU", "1,4", "1,1"]
            or lines[-1] != "END\t6"):
        raise SystemExit("unexpected OVP1 CPU IR capture")
    for seq, row in enumerate(lines[2:8]):
        fields = row.split("\t")
        if len(fields) != 4 or fields[:2] != ["T", str(seq)] or fields[3] != "bf8e0000":
            raise SystemExit(f"trial {seq} did not return the exact score -1.109375")
    print("PASS: synthetic OpenVINO CPU IR weighted score, six exact outputs")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="action", required=True)
    commands.add_parser("generate").add_argument(
        "directory", type=Path, help="empty existing private lab directory"
    )
    commands.add_parser("check-cpu").add_argument("capture", type=Path)
    args = parser.parse_args()
    if args.action == "check-cpu":
        check_cpu(args.capture)
        return
    with (args.directory / "fixture.xml").open("xb") as xml:
        xml.write(XML.encode("ascii"))
    with (args.directory / "fixture.bin").open("xb") as weights:
        weights.write(struct.pack("<4f", 0.5, -0.25, 1.0, 0.125))


if __name__ == "__main__":
    main()
