# Canonical physical CAS and retention

Source #1 74bd382474c37303518c1d31ddd7de8143c68023. Connects the leased local cas-v1 store (SHA-256, exact-length streaming, no-clobber publication, fsync, bounded reads, scoped identity), logical and persistent volume quotas, retirement evidence and explicit orphan review/sweep with 24-hour grace. The sweep only touches never-tracked blobs; pending intent blocks adoption. No automatic GC or dispatch. Existing model/scheduler/transfer laboratory stores are not silently migrated or treated as identical. The canonical store is the authority for the newly integrated persistence APIs only.

SQLite-only fixture backup/restore and restore audit fail closed on any physical layout, even empty or interrupted. New DB initialization refuses a pre-existing CAS layout. Authenticated bundle materialization helpers excluded until backup envelope and vault integration. No physical files are modified by this code delivery.

Regression sources imported from #1 for exact bytes/dedup, cancellation, limits, missing/corrupt/symlink files, logical/volume quotas, tombstones and reviewed orphan reconciliation. No builds, tests, real migrations or manual CI executed.

```sh
cargo test -p ai-persistence --test physical_cas
```
