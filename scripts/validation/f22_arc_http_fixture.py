"""Test double for the pinned llama-server HTTP and layer-trace contract.

No llama.cpp or GPU is called here. Bind only loopback, use no external input.
"""
from http.server import BaseHTTPRequestHandler, HTTPServer
import json
from pathlib import Path
import sys


def main():
    args = sys.argv[1:]
    label = "Fixture Arc (not hardware)"
    mode = Path("fixture-mode").read_text().strip()
    if args == ["inventory"]:
        bdf = "0000:00:03.0" if mode == "live-bdf-changed" else "0000:00:02.0"
        print("AGP1\t1579b02545274244eb159d204218d8dfab37baf0\tVULKAN\tINVENTORY")
        print("D\tVULKAN\tIGPU\t56756c6b616e30\t" + label.encode().hex()
              + "\t" + bdf.encode().hex() + "\t-\t-")
        print("END")
        return
    if args == ["--list-devices"]:
        if mode == "switch-after-cpu" and Path("received").exists():
            label = "Different adapter"
        print("Available devices:")
        print(f"  Vulkan0: {label} (1024 MiB, 768 MiB free)")
        if mode == "ambiguous":
            print(f"  Vulkan1: {label} (512 MiB, 256 MiB free)")
        return
    def value(key):
        return args[args.index(key) + 1]

    device = value("--device")
    selected = "CPU" if device == "none" else device
    if value("--host") != "127.0.0.1" or device not in ("none", "Vulkan0"):
        raise SystemExit("fixture requires local CPU or single labelled Vulkan device")
    if value("--fit") != "off" or value("--n-gpu-layers") != ("0" if device == "none" else "3"):
        raise SystemExit("fixture requires exact reviewed placement flags")

    key = Path(value("--api-key-file")).read_text().strip()
    for layer in range(3):
        assigned = "CPU" if mode == "wrong-output" and layer == 2 and device != "none" else selected
        print(f"load_tensors: layer {layer:3} assigned to device {assigned}, is_swa = 0",
              file=sys.stderr, flush=True)

    class Handler(BaseHTTPRequestHandler):
        def log_message(self, *_):
            pass

        def send(self, code, payload=b"{}", mime="application/json"):
            self.send_response(code)
            self.send_header("Content-Type", mime)
            self.send_header("Content-Length", str(len(payload)))
            self.end_headers()
            self.wfile.write(payload)

        def authorized(self):
            return self.headers.get("Authorization") == f"Bearer {key}"

        def do_GET(self):
            if self.path == "/health" or self.path == "/v1/models" and self.authorized():
                self.send(200)
            else:
                self.send(401)

        def do_POST(self):
            if self.path != "/v1/chat/completions" or not self.authorized():
                self.send(401)
                return
            req = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
            if (req["messages"] != [{"role": "user", "content": "ab"}] or not req["stream"]
                    or req.get("cache_prompt") is not False or req.get("timings_per_token") is not False):
                self.send(400)
                return
            with Path("received").open("a", encoding="ascii") as f:
                f.write(selected + "\n")
            content = "bbb" if mode == "different" and device != "none" else "aaa"
            if mode == "empty" and device != "none":
                content = ""
            prompt_tokens = 2 if mode == "different-work" and device != "none" else 1
            timing = {"cache_n": int(mode == "cached" and device != "none"), "prompt_n": prompt_tokens,
                      "prompt_ms": 8.0, "predicted_n": 3, "predicted_ms": 4.0}
            final = {"choices": [], "usage": {"prompt_tokens": prompt_tokens,
                     "completion_tokens": 3, "total_tokens": prompt_tokens + 3}}
            if mode != "missing-timings" or device == "none":
                final["timings"] = timing
            chunks = [
                {"choices": [{"index": 0, "delta": {"content": content}, "finish_reason": None}]},
                {"choices": [{"index": 0, "delta": {}, "finish_reason": "length"}]},
                final,
            ]
            raw = "".join(f"data: {json.dumps(row)}\n\n" for row in chunks) + "data: [DONE]\n\n"
            self.send(200, raw.encode(), "text/event-stream")

    with HTTPServer(("127.0.0.1", int(value("--port"))), Handler) as server:
        server.serve_forever()


if __name__ == "__main__":
    main()
