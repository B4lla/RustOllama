# F01 canonical metadata 23–26

Source #1 74bd382474c37303518c1d31ddd7de8143c68023. Integrates node identity epochs, inventory and resource leases; delegation budgets, sealed tasks, attempts, results and memory consent; workspace revisions/deltas, snapshot leases, transfers and patch reviews; test profiles and durable execution receipts. No pairing, transport, resource admission, patch apply, testing or dispatch is activated. Existing node, scheduler, workspace and agent-core laboratory journals remain separate until explicit adapters can preserve their authority and recovery fences.

New DBs use v26; upgrade from 1–25 is explicit and transactional. Added 28 tables and 146 schema objects to the existing inventory, matching the source DDL names/types. Four canonical relationship queries run before commit. The versioned nonempty metadata guard covers all added tables, including retained revoked node epochs. Regression sources cover rollback on a v26 collision, missing revocation guard and refusal of fixture backup/restore audit with a revoked node. Existing v13–22 regressions remain.

No CI, builds, tests or actual migration execution. Physical node inventory/lease reconciliation, delegation and workspace/test adapters, remaining migrations and lockfiles/checksums are pending.

```sh
cargo test -p ai-persistence --test migration_atomicity --test backup_inventory --test restore_audit
cargo test -p ai-daemon --test smoke --test diagnostic
```
