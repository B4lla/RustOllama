# F01 canonical migration 14

Source #1 74bd382474c37303518c1d31ddd7de8143c68023. Activate only canonical logical CAS metadata: immutable blobs, scoped references and retained leases/tombstones. Do not register, migrate, unlink or collect physical bytes in the separate F03 store. Explicit upgrade from 1–13; new instances use 14. Integrity checks the required tables, nine triggers and the canonical relationship query. Backup inventory enumerates the three new tables and indexes/triggers. Any CAS row blocks unencrypted fixture backup/restore and the offline restore audit until authoritative reconciliation exists; physical CAS remains Unknown. No product authority or writer API is enabled.

Regression source covers all legacy versions, rollback on a v14 collision and nonempty CAS fail-closed behavior. No tests, builds, migration execution or manual CI run. Lockfile/checksums and physical F01/F03 reconciliation remain open.

```sh
cargo test -p ai-persistence --test migration_atomicity --test backup_inventory --test restore_audit
cargo test -p ai-daemon --test smoke --test diagnostic
```
