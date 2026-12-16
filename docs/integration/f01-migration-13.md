# F01 canonical migration 13

Source #1 74bd382474c37303518c1d31ddd7de8143c68023. Activate only migration 13. Keep the integrated v12 queue
batch, guarded clock, supervised recovery, replay, browser and workspace APIs.
All three expiry routes and batch/operator cancel now use the canonical v13
queries. Fixture restore uses restore quarantine only for v13 and retains
the original legacy SQL for old snapshots. Inventory verifies the added
column and trigger, integrity checks the reason and original history.
Historical cancellations remain NULL. No migration executes during this
change. Initialization and explicit upgrade advance to v13; v1–12 are
still accepted as upgrade sources. Existing databases require explicit
upgrade, never automatic overwrite.

The remaining #1 migrations 14–44 are not activated in this phase.
No compile, CI or tests run. Root lockfile and checksums remain pending.

```sh
cargo test -p ai-persistence --test migration_atomicity --test maintenance_jobs --test backup_inventory --test backup_manifest
cargo test -p ai-daemon --test smoke --test diagnostic --test supervised_maintenance
```
