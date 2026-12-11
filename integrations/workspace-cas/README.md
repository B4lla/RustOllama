# F04 ↔ F03: workspace checkpoint bridge

Status: integration source written against PR #5 head `5aa5e9da6e36aed02b340b34570e27b1ec8d051a`. Not buildable on PR #6 alone because the base model-store has no shared-cas-lab feature. No branch merge, remote Git dependency or second CAS. This is a separate Cargo workspace until reconciliation, with local path dependencies and pinned versions. After both branches are integrated:

```sh
cargo test --manifest-path integrations/workspace-cas/Cargo.toml
cargo clippy --manifest-path integrations/workspace-cas/Cargo.toml --all-targets -- -D warnings
```

Generate and review the integration lockfile before using --locked; reconcile dependencies and then make this a main-workspace member if approved. Eleven tests written, not run (one new Unix-only V4 case). The public SharedCas signatures used by this bridge were also checked against PR #5 head `d03f7effca025ca1c943d1455390e1d1c5459644`; this is static inspection, not compilation.

- CaptureOptions requires an explicitly authorized exact owner/workspace/project scope (no conversation), unique attempt tag (max 40), timestamp and F03 limits. Run on a blocking worker, outside an async Tokio executor. The scope is not authentication.
- Capture preflights the F03 maximum of 256 snapshot references (255 unique payloads + manifest); dedup uses F03 verified blobs, per-attempt live revision refs, atomic CAS snapshot membership publication. The returned CheckpointHandle contains tag, manifest hash and snapshot ID; persist the handle through the authoritative project catalog after reconciliation.
- Restore loads the exact active snapshot for the scope, validates tag/label/keys/payloads, rejects released snapshots and verifies the manifest membership exactly; every read is CAS verified and bounded. Restore only to a newly selected private destination.
- A failure may leave live attempt refs or an already published snapshot. Do not retry with a different tag blindly or retire refs automatically. Reconcile with F03 inventory and explicit release/retire; same-tag retries require same timestamp and inputs. No automatic GC or release. The snapshot pins live refs; durable metadata and encryption/backups depend on F03, not this adapter. No claim that all live CAS objects are encrypted.
- No product authentication, no OS race isolation, no in-place cutover, no watcher, no UI. CAS root must be private and separate from workspace roots, destination must be explicitly authorized by host. Preserve the F04 eligible tree policy and omitted metadata.
- V2/V3 opt-in capture uses the same CAS refs/snapshots and rejects stale review before opening CAS. Inspect and audit exact handles; compare immutable manifests sequentially under the same caller scope (no atomic multi-snapshot observation). Audit materialized trees and compare against workspace/session without saving buffers. Reader/capture operations attempt explicit close even after operation errors; uncertain effects are never automatically cleaned up. V2/V3 timestamp precision and CAS integration remain unvalidated.
- V4 opt-in preserves ordinary Unix mode bits with owner-readable files and owner-rwx directories, rejecting special bits. Capture preflights exact mode review; non-Unix restore refuses V4. No owner, ACL or extended attributes; no change to CAS schema.
