# F01 canonical metadata 33–38

Source #1 74bd382474c37303518c1d31ddd7de8143c68023. Integrates exact placement, delegated inputs/context lineage, question gates and cancellation, managed manifest/file bindings, managed test attempts/stops and bounded receive journals. Historical rows are retained without invented receipts or adoption. This is additive metadata, not dispatch, physical transfer, test execution or filesystem authority. Existing F15/F19/F04 services and journals retain their current authority until explicit reconciliation.

New DBs use v38; explicit upgrade from 1–37 is transactional. Added 14 tables and 72 schema objects, checked against canonical DDL names/types; six canonical relationship queries and existing versioned metadata guards cover the additions. Regression sources include late v38 rollback and absence of fabricated managed receipts. Daemon display regression expectations are adjusted with the next schema block.

No CI, builds, tests or actual migration execution. Physical service adapters, credential custody, remaining migrations and lockfiles/checksums are pending.
