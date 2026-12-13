# Canonical physical skills, connector schemas and authority

Source #1 74bd382474c37303518c1d31ddd7de8143c68023. Reuses canonical CAS, extension epochs, exact session exposure and tool policy. Physical skill import validates the bounded flat document, manifest and explicit selection before reading. Context toolset selection is bounded and deterministic; load exact stored schema bytes, recheck scope, account/catalog revision, expiry and exposure. Schema and argument validation deliberately use a conservative profile, reject unsupported constraints, duplicate keys and changed exact bytes; no general JSON Schema claim.

Connector call bindings and reservation use the existing tool-scope feature, exact tool intent/arguments/schema and per-call review; no network dispatch or automatic tool approval. No installation of executable code or sending skill content to providers. Six additional regression sources imported (connector-bound test feature-gated); no builds, tests, real migrations or manual CI executed.

```sh
cargo test -p ai-persistence --test extension_metadata --features tool-scope
```

## Central credential journal and host attachment

Broker under existing tool-scope feature supports narrowly scoped Git PR reads, subscription-provider turns and reviewed connector reads. Grant is not bearer authorization; request/policy/peer/attempt are pinned, expiry and nonce are checked, full token budget reserved, unresolved effects retained across restart. No credentials or raw payloads are exported. The daemon credential-marketplace feature exposes only redacted status, never execution or transport authority.

Optional Linux credential-host and credential-linux features attach the existing provider-gateway startup configuration to the exact leased F01 Instance, using kernel UID and an independent rollback-protected anchor. Linux session-bus attachment requires explicit persistent collection boundary and verifies local socket identity. No second lease, implicit provisioning, backend fallback or real secret-store operation. Windows host composition, actual transport/adapter routing, lockfile synchronization and UI remain pending. Four broker regressions (tool-scope) and two Linux host regressions imported, not executed.

```sh
cargo test -p ai-persistence --features tool-scope --test nodes_delegation_memory
cargo test -p ai-persistence --features credential-host --test credential_host
```
