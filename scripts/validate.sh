#!/usr/bin/env bash
set -euo pipefail
cd -- "$(dirname -- "$0")/.."
command -v cargo >/dev/null || { echo 'Cargo is required; install the pinned toolchain via rustup.' >&2; exit 127; }
if [[ ! -f Cargo.lock ]]; then
    echo "Missing Cargo.lock; run cargo generate-lockfile and review before validation." >&2
    exit 2
fi
# CI and local acceptance must use a reviewed, committed lockfile, not a
# silently resolved one. The staging review is a separate manual operation.
git ls-files --error-unmatch -- Cargo.lock >/dev/null 2>&1 || { echo 'Cargo.lock is not tracked.' >&2; exit 2; }
git diff --quiet HEAD -- Cargo.lock || { echo 'Cargo.lock differs from HEAD; review and commit it first.' >&2; exit 2; }
rustc --version --verbose
cargo --version
cargo metadata --locked --format-version 1 >/dev/null
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
# F06 adapters are deliberately opt-in in the product. Validate the combined
# laboratory features explicitly; default workspace tests do not compile them.
cargo test --locked -p ai-agent-core --features agent-history-lab,agent-manual-tools-lab,agent-resident-lab
cargo clippy --locked -p ai-agent-core --features agent-history-lab,agent-manual-tools-lab,agent-resident-lab --all-targets -- -D warnings
cargo build --workspace --release --locked
cargo tree --locked -e features
cargo run --locked -p ai-cli -- doctor --json
git diff --exit-code HEAD -- Cargo.lock
