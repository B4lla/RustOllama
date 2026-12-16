# Canonical GGUF import, ranked retrieval and saved inventory

Source #1 74bd382474c37303518c1d31ddd7de8143c68023. Reuses existing ai-gguf-format crate (no replacement parser) and F01 physical CAS. Imports exact weights and generated manifest with a single SQL transaction, immutable weight binding, bounded GGUF metadata parsing and digest verification. Legacy manifests require explicit verified binding; verified tags check exact revision bytes before publication. This does not validate all tensors or activate inference.

Offline BM25 retrieval accepts an explicit allowlist of current workspace-bound source revisions, verifies exact physical bytes, bounds scan and result budgets, and revalidates the private selection before materializing fragments. No embeddings, network, automatic context injection or cross-scope access.

Persisted model/attachment inventory is paginated, excludes unbound model weights, preserves attachment revocations and is not proof of disk presence or runtime eligibility. Imports canonical SQL and regression sources. Full context payload test remains deferred until delegated lineage is connected. Existing F03 model store and F10 runtime paths are not migrated by this commit; Cargo.lock remains pending.

```sh
cargo test -p ai-persistence --test integrated_models --test integrated_attachments
```

No builds, tests, real migrations or manual CI executed.

## Daemon and native offline library

Adds explicit installed-models and saved-attachments paged projections without manifest/weight refs or payloads; the former uses a composite cursor. Shared GPUI/Floem offline Library loads the first page of saved model revisions (global local owner) and exact workspace attachments, marks revoked attachments, distinguishes recorded inventory from disk verification, and indicates additional pages. No automatic inference, payload access or UI mutation. Regression sources cover labels, cursor limits and scope. No live UI or runtime executed.
