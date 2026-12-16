# F01 canonical metadata 15–18

Source #1 74bd382474c37303518c1d31ddd7de8143c68023. Activate model/workspace revisions, scheduler metadata, durable question metadata and tool authority journal. These are canonical metadata tables, not replacement engines. Existing F03, F16 and F17 laboratory journals remain separate; no scheduler dispatch, approval, provider execution or physical CAS operation is enabled.

New DBs use v18; explicit upgrade from 1–17 applies missing steps atomically. Canonical schema objects and table columns are checked on open/integrity; the four canonical relationship queries run before upgrade commit. Inventory counts all 17 added tables. Any nonempty canonical table since v14 blocks plaintext fixture backup/restore and incomplete restore audit, including records without CAS dependencies. The former CAS-specific guard is superseded by the versioned table inventory.

Tests written for all upgrade versions, rollback from v14 on v18 collision and policy-only backup/audit refusal. Existing migration 13/14 history tests retained. No CI, builds, tests or actual migrations executed. API adapters, physical authority, reconciliation, remaining migrations and lockfiles/checksums are pending.
