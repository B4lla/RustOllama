# F01 canonical metadata 19–22

Source #1 74bd382474c37303518c1d31ddd7de8143c68023. Integrates canonical context revisions/receipts/compaction, attachment and retrieval references, reviewed extension installations/catalogs and provider account epochs/session/turn/usage bindings. No plaintext attachment cache, login, OAuth, vault secret, provider launch or execution is enabled. Existing browser ledger, marketplace cache, connector journal and provider profiles retain their separate authorities until explicit adapters are reconciled.

New DBs use v22; upgrade from 1–21 remains explicit and transactional. Added 25 tables and 125 schema objects to the existing inventory, matching the source DDL names/types. Existing versioned object, column and nonempty metadata guards now cover all new tables. Four canonical relational integrity queries run before commit. Revoked provider metadata without CAS also blocks plaintext fixture backup and incomplete restore audit. Regression sources include v22 collision rollback, missing revocation guard and retained revoked epoch.

No CI, builds, tests or actual migration execution. API adapters, F01/F18 vault binding, context-engine reconciliation, extension journal reconciliation, remaining migrations and lockfiles/checksums are pending.

```sh
cargo test -p ai-persistence --test migration_atomicity --test backup_inventory --test restore_audit
cargo test -p ai-daemon --test smoke --test diagnostic
```
