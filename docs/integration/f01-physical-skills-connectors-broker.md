# Canonical physical skills, connector schemas and authority

Source #1 74bd382474c37303518c1d31ddd7de8143c68023. Reuses canonical CAS, extension epochs, exact session exposure and tool policy. Physical skill import validates the bounded flat document, manifest and explicit selection before reading. Context toolset selection is bounded and deterministic; load exact stored schema bytes, recheck scope, account/catalog revision, expiry and exposure. Schema and argument validation deliberately use a conservative profile, reject unsupported constraints, duplicate keys and changed exact bytes; no general JSON Schema claim.

Connector call bindings and reservation use the existing tool-scope feature, exact tool intent/arguments/schema and per-call review; no network dispatch or automatic tool approval. No installation of executable code or sending skill content to providers. Six additional regression sources imported (connector-bound test feature-gated); no builds, tests, real migrations or manual CI executed.

```sh
cargo test -p ai-persistence --test extension_metadata --features tool-scope
```
