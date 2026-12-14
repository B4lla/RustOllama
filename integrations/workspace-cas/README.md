# F04 ↔ F03: workspace checkpoint bridge

The bridge was validated in an isolated checkout of develop `f96463eb513d054b68f786a54bcaa58e8a74f76c` with the model-store crate, CAS lab schemas and workspace dependency pins from PR #5 `a2096cd862f530178ce827d4660efb93d4757c42`. The bridge remains a separate Cargo workspace while PR #5 is open.

With Rust 1.85.1, the bridge passed 10 tests on Windows and 11 on Linux, including the Unix mode preservation case. Strict Clippy passed for the bridge on both platforms. This uses a locally resolved integration lockfile.

```sh
cargo test --locked --manifest-path integrations/workspace-cas/Cargo.toml
cargo clippy --locked --manifest-path integrations/workspace-cas/Cargo.toml --all-targets -- -D warnings
```

Re-run these checks against the merged PR #5 and its final lockfile. Product authorization and persistent ownership of checkpoint handles remain open.

- CaptureOptions requires an explicitly authorized exact owner/workspace/project scope (no conversation), unique attempt tag (max 40), timestamp and F03 limits. Run on a blocking worker, outside an async Tokio executor. The scope is not authentication.
- Capture preflights the F03 maximum of 256 snapshot references (255 unique payloads + manifest); dedup uses F03 verified blobs, per-attempt live revision refs, atomic CAS snapshot membership publication. The returned CheckpointHandle contains tag, manifest hash and snapshot ID; persist the handle through the authoritative project catalog after reconciliation.
- Restore loads the exact active snapshot for the scope, validates tag/label/keys/payloads, rejects released snapshots and verifies the manifest membership exactly; every read is CAS verified and bounded. Restore only to a newly selected private destination.
- A failure may leave live attempt refs or an already published snapshot. Do not retry with a different tag blindly or retire refs automatically. Reconcile with F03 inventory and explicit release/retire; same-tag retries require same timestamp and inputs. No automatic GC or release. The snapshot pins live refs; durable metadata and encryption/backups depend on F03, not this adapter. No claim that all live CAS objects are encrypted.
- No product authentication, no OS race isolation, no in-place cutover, no watcher, no UI. CAS root must be private and separate from workspace roots, destination must be explicitly authorized by host. Preserve the F04 eligible tree policy and omitted metadata.
- V2/V3 opt-in capture uses the same CAS refs/snapshots and rejects stale review before opening CAS. Inspect and audit exact handles; compare immutable manifests sequentially under the same caller scope (no atomic multi-snapshot observation). Audit materialized trees and compare against workspace/session without saving buffers. Reader/capture operations attempt explicit close even after operation errors; uncertain effects are never automatically cleaned up. V2/V3 timestamp precision and CAS integration remain unvalidated.
- V4 opt-in preserves ordinary Unix mode bits with owner-readable files and owner-rwx directories, rejecting special bits. Capture preflights exact mode review; non-Unix restore refuses V4. No owner, ACL or extended attributes; no change to CAS schema.
