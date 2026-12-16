# F01 Windows canonical owner and account metadata

Migration 0046 is imported unchanged from #1 `f986ab8a54029f61cd6344a05b861b37837eb639`. Existing turn-binding writes now persist the exact capability revision, and backup/schema inventories distinguish pre-46 historical receipts. No legacy capability is invented.

Migration 0047 introduces one mutually exclusive Windows SID binding alongside the existing Linux UID binding. It does not duplicate provider epochs. The existing provider_account_birth trigger admits only native Claude subscription metadata for the exact Windows owner; all prior epoch/revocation constraints are retained. Windows owner and F18 ownership are immutable and checked. Scope/session/remote job authority remains Linux-only.

Existing native account write, exact proof match and latest account listing share a platform-resolved owner. Windows methods derive the current principal, validate ACLs and require its persistent binding; they are trusted in-process APIs, not IPC. A caller must independently verify provider identity, isolation and entitlement. No dispatch or provider contact. Credential host now rejects a conflicting Windows binding.

Schema changes, backup inventory and new entrypoints are untested; migration must be reconciled with any other PR schema changes before merge. No tests/build/validation/manual CI. Lockfiles/checksums remain pending.
