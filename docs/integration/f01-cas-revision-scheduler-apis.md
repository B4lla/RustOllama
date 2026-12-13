# F01 canonical metadata APIs (v44)

Source: #1 74bd382474c37303518c1d31ddd7de8143c68023. Import CAS metadata references/pins/leases/tombstones, immutable model tags/revisions and workspace revision/head/snapshot APIs, paused schedule authoring, bounded recovery and reviewed timing/closure. Reuse the same live UID/scope lookup within transactions; retain existing F03/F16 lab physical stores and dispatch authorities. No physical CAS publishing, GC, weight loading, file access, scheduling or dispatch is connected by this commit. Scheduler payload proof is deliberately deferred until a single physical CAS reader is reconciled; do not treat logical references or timing review as execution permissions. The v41 retirement trigger retains original hash evidence after logical tombstone. Existing quotas/retention guards apply at SQL level; full quota API and actual storage reconciliation remain pending.

Imported regression sources exercise metadata deduplication, scope, pins and leases, immutable revisions/tag history, exact head/epoch, paused drafts, recovery retaining uncertain slots and timing digest. Added v44 retirement receipt regression. The physical scheduler payload test was not imported because its physical authority is not present. No builds, tests, migrations or CI manual execution.

```sh
cargo test -p ai-persistence --test cas_revisions --test scheduled_jobs
```
