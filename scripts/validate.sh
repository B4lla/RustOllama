#!/usr/bin/env bash
set -euo pipefail
cd -- "$(dirname -- "$0")/.."
command -v cargo >/dev/null || { echo 'Cargo is required; install the pinned toolchain via rustup.' >&2; exit 127; }
rustc --version --verbose
cargo --version
if [[ ! -f Cargo.lock ]]; then
    echo "Missing Cargo.lock; run cargo generate-lockfile and review before validation." >&2
    exit 2
fi
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo build --workspace --release --locked
cargo tree --locked -e features
cargo run --locked -p ai-cli -- doctor --json
