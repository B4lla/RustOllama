#!/usr/bin/env bash
set -euo pipefail
# Do not print hostname, IP addresses, serials, secrets, or environment variables.
printf 'kernel: '; uname -sr
printf 'architecture: '; uname -m
if [[ -r /proc/meminfo ]]; then grep '^MemTotal:' /proc/meminfo; fi
if [[ -r /sys/fs/cgroup/memory.max ]]; then printf 'cgroup memory.max: '; cat /sys/fs/cgroup/memory.max; fi
if [[ -r /sys/fs/cgroup/cpu.max ]]; then printf 'cgroup cpu.max: '; cat /sys/fs/cgroup/cpu.max; fi
if command -v lscpu >/dev/null; then LC_ALL=C lscpu | grep -E '^(Architecture|CPU\(s\)|Model name|Thread\(s\) per core|Core\(s\) per socket):' || true; fi
for tool in rustup rustc cargo git cmake llama-bench llama-server rpc-server codex claude iperf3; do
  if command -v "$tool" >/dev/null; then printf '%s: on PATH\n' "$tool"; else printf '%s: not on PATH\n' "$tool"; fi
done
printf '%s\n' 'Inventory only. No runtime launched. GPU/NPU/VRAM not probed.'
