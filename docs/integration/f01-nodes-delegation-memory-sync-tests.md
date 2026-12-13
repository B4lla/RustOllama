# Canonical node, delegation, memory, sync and test metadata

Source #1 74bd382474c37303518c1d31ddd7de8143c68023. Connects v23–26 metadata APIs to the integrated F01 store. Node identity epochs, capacity observations, shared memory domains and resource reservations are persisted and scoped. Expiration or revocation is not proof of resource release. Delegation budgets and ordered dependency graphs enforce exact run/session, workspace revision, bounded task count, parallelism and token budgets; recovery preserves uncertain attempts. Project memory consent and revision/tombstone operations are explicit; reenabling memory cannot resurrect prior consent epochs. Sync metadata covers project roots, revision deltas, snapshots, transfer receipts, patch review and release evidence. Test profiles and job declarations are versioned, idempotent and recover conservatively with both leases retained.

These are trusted offline host declarations; no authenticated pairing, physical capacity measurement, agent dispatch, actual file transfer, patch application, semantic retrieval or test process execution is added. Existing runtime authorities remain independent until explicitly reconciled. Imported eight metadata regression tests from canonical source (four per file); physical and managed lifecycle tests intentionally deferred.

```sh
cargo test -p ai-persistence --test nodes_delegation_memory --test sync_test_jobs
```

No builds, tests, real migrations or manual CI executed.

## Daemon projections

Ten queries expose node inventory, resource reservations, delegated DAG tasks, project memory consent/records, project roots, snapshot leases, patch bundles and test jobs/results. Output is bounded and scoped; memory payload and evidence, host credential material and physical paths are excluded. Capacity observations are historical rather than probes, unreleased reservations are explicitly distinguished from free resources, and authorization flags remain false. Regression source covers empty pages, wrong scope, retired project and oversized page rejection. Live runtime integration remains pending.
