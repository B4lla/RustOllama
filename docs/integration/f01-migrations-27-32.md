# F01 canonical metadata 27–32

Source #1 74bd382474c37303518c1d31ddd7de8143c68023. Integrates exact model weight references, verified retrieval/workspace bindings, session-local attachment chunk bindings, context compaction policy and attempt journal, and exact connector schema/call bindings. Historical unbound rows remain unbound; no metadata is inferred or backfilled. A declaration or view is not authority to load weights, release leases, read attachments, compact context or dispatch an external connector. Existing physical CAS, retrieval, browser, provider and broker services remain unchanged until their explicit adapters are reconciled.

New DBs use v32; upgrade from 1–31 remains explicit and transactional. Added 7 tables and 40 schema objects to the existing inventory, matching canonical DDL names/types. Six integrity queries and the existing metadata guards cover the new records. Regressions cover late v32 rollback, missing connector view, absence of invented bindings on upgrade, and all legacy schema versions. Daemon display regression expectations are adjusted separately.

No CI, builds, tests or actual migrations executed. Physical verification, connector credentials/dispatch authority, compaction runtime, remaining migrations and lockfiles/checksums are pending.
