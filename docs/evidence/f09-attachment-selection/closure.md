# F09 — explicit references and index invalidation

D69/D71/D72. Adds selection of already-resolved exact file references, segment-bounded folder labels and physical line ranges, using the existing authorization list and revision. No filesystem resolution or external transfer. Intersecting line selections may contain adjacent lines from the same chunk; actual range is exposed. Deduplication occurs before applying byte/chunk budget; omitted count is visible. No tokens guessed, and no whole-folder concatenation by default. Cooperative cancellation returns no partial selection.

Atomic in-memory withdrawal verifies all exact hashes and scope/revision before changing any entry, rejects duplicate/stale/foreign references, reclaims capacities and advances revision once. Document metadata inventory gives host page/derivative lineage; invalidate_indexed rejects references outside that document, even after the read grant is withdrawn. Host supplies the actual indexed subset; durable inventory, watcher, transaction with grant revocation and payload deletion remain open. No privilege comes from a hash, label, or model request.

## Validation deferred
```sh
cargo test --locked -p ai-context-engine --test attachment_selection
cargo test --locked -p ai-context-engine --test retrieval --test document_attachments
cargo test --locked -p ai-context-engine --features image-lab,document-lab
```
Five tests written, none executed. Integration with actual file handles, @diff resolver, FTS5, tokenizer, CAS and authenticated revocation remain pending.
