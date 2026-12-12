# Model-store / CAS / daemon integration

Source #5 a2096cd862f530178ce827d4660efb93d4757c42; previous integration 1b248990812b3267e5dbba162201bd00ed3c577e. The existing local model
store gains reference history, pin/hold protection, exact expected-size
admission, reviewed Ollama import and explicit remote acquisition.
Keep the current F15 bounded verification, manifest location, existing-only
open and explicit lock release. Existing-only open never initializes
references; catalogue lookup fails without the directory instead of
silently reconstructing history. Initializing a legacy root with Store::open
is a separate explicit operation and is not anti-rollback protection.

The F03 SharedCas and backup laboratory is opt-in. SQL remains in
persistence/labs/f03 (not F01 product migrations). The daemon exposes the
explicit CAS laboratory commands with platform features only; ordinary serve
does not start backups, downloads, cleanup or restoration. No CAS switch-over,
new product DB, credential export or deletion is authorized. Separate lab
vaults are not an F18 authority.

Pending: canonical #1 CAS metadata / tombstone integration, F18 native vault
unification, product lease and UI, dependency resolution, MSRV, checksum,
compile and tests. The #5 source has no Cargo.lock; retain the integration
lock as a baseline until Cargo resolves the new crypto, HTTP and calendar
dependencies. No fabricated lock entries or CI execution.

Validation pending:
```sh
cargo generate-lockfile
cargo metadata --locked --all-features --format-version 1
cargo test --locked -p ai-model-store --features shared-cas-lab,remote-http-lab,encrypted-backup-lab
cargo check --locked -p ai-daemon --features linux-cas-backup-lab
cargo check --locked -p ai-daemon --features windows-cas-backup-lab
```
Run platform-specific checks on their respective OS.
