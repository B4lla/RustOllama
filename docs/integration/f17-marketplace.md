# Marketplace integration

PR #23 82516d4ac0c6665dfe925b7a02918fa763200381. Reuses existing F17 connector manager, F13 dispatcher,
schema validation and scope policy, and F18 credential service. Catalog,
registry, discovery, OAuth, reviewed selection, installation journal contracts,
and opt-in transports are added. F18 principal-wide revocation is connected
to a live F01 conversation check, followed by local exposure invalidation.
The standalone OAuth vault laboratory is not enabled by the daemon and is
not the product credential authority. No provider requests were made.

Model marketplace uses the existing F03 Store, acquisition spec and verified
manifest checks. The new reviewed_acquisition bridge binds the exact
catalog revision, owner, artifact, source, observed strong artifact ETag
and expiry; it is a candidate, not an execution or download authorization.
The other #23 versioned tag and download queue implementations are NOT
imported: avoid two authoritative tag histories or parallel writers. The
metadata cache is a dedicated rebuildable SQLite schema, not a migration
or installation authority. No automatic download, OAuth, refresh, install,
or tool execution is enabled.

Remaining: canonical F01 sidecar lifecycle, installation journal adapter,
live OAuth/MCP dispatch and F18 credential authority, UI/IPC, queue bridge
and hardware observations. Source download-specific tests are not imported
because the alternate download implementation is not imported. Imported
metadata tests and new bridge test are not executed. Cargo.lock and
SHA256SUMS require reconciliation, no CI or compilation executed.

```sh
cargo test -p ai-tool-broker
cargo test -p ai-tool-broker --features mcp-http-lab,oauth-loopback-lab,signed-package-lab
cargo test -p ai-model-store --test marketplace --test upstream
cargo test -p ai-persistence --test marketplace_cache
cargo test -p ai-daemon --features credential-marketplace
```
