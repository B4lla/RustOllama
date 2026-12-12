# Native workbench integration

Source #3 85a91415935b43850eb33bbaadf4a8c9ea36dd91. Import both standalone GPUI/Floem candidates and common
model. No toolkit selected without measured acceptance; no root workspace
GUI dependencies added. Share the existing model-store inventory and
F01 offline review, preserving the current schema/instance lock and
F24 performance exports. Fix source Config/View mixup for offline DB.
The new explicit Browser receipt read uses the same canonical F11 parser,
cancellable worker, exact hash and bounded inert source projection.
No network call, provider export, approval or model prompt is generated.

Existing GUI panels remain a mixture of synthetic fixtures, local
observations and reviewed metadata. No production service/transport
selection, live notification subscription, native process activation or
physical UI acceptance is claimed. No compile, CI or tests run.
Root and standalone lockfiles remain unresolved.

```sh
cargo run -p ai-cli -- perf fixtures /absolute/new-fixtures
cargo test --manifest-path apps/ui-spike/common/Cargo.toml
cargo test --manifest-path apps/ui-spike/common/Cargo.toml --features diagnostic-ipc,offline-db
cargo run --manifest-path apps/ui-spike/gpui/Cargo.toml --features offline-db -- /absolute/new-fixtures
```
