# Canonical workspace manifests, receive and managed testing

Source #1 74bd382474c37303518c1d31ddd7de8143c68023. Connects v36–38 metadata to canonical CAS. Manifests describe exact workspace revisions and reviewed roots; portable paths, file count, byte limits and digests are validated. Delta and three-way overlay review preserve local changes and report conflicts without applying them. File inventory is scoped to an exact saved manifest/root and paginated.

Receive plans bind snapshot, root, ordered manifest, exact chunk sizes and digests. Stage and resume reject conflicting replay, expired/revoked snapshots and corrupt content. Materialization creates a private temporary copy, not a mutation of the primary workspace. No remote listener, automatic synchronization or filesystem traversal is enabled.

Managed test review binds exact profile, platform, pinned revision and transfer receipt. Admission reserves resource/snapshot leases, explicit lifecycle records start/cancel/stop and stores verified bounded output. Uncertain stops keep both leases; nonzero exit is failure. A newer primary revision does not silently replace the reviewed test input. No test process is launched by these APIs.

Ten additional regression sources imported. Pairing and remote claim tests deferred to the next commit. No builds, tests, real migrations or manual CI executed.

```sh
cargo test -p ai-persistence --test sync_test_jobs
```

## Reviewed node authority and remote claims

Integrates durable one-time pairing decisions, epoch rotation, grant expiry/revocation, channel/peer binding, byte and call budgets, exact slot claims and reconciliation. The local host must independently authenticate the peer and out-of-band review; these APIs do not perform TLS, issue certificates or trust a peer-supplied identity. Pending claims remain uncertain across restart and cannot automatically replay. Read/stage wrappers recheck exact authority and content. Two offline daemon queries expose redacted pairing and grant status, explicitly not transport authentication or authorization. Five additional canonical regression sources imported. No network, process launch or validation execution.
