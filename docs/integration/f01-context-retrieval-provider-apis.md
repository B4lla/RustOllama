# F01 canonical context, retrieval and provider APIs

Source #1 74bd382474c37303518c1d31ddd7de8143c68023. Connects immutable context items, ordered sealed revisions, token observations, reviewed compact/undo shape, attachment and derivative metadata, retrieval source/chunk revisions, provider account epochs, capabilities, saved session/turn bindings and usage receipts. Live UID/scope checks use the existing F01 transaction. A historical provider session is an observation, not permission to reconnect. API billing cannot bind a session. Unknown usage stays unknown rather than zero. Exact provider session retry does not change binding identity. No credentials, account login, external requests, physical attachment reads, tokenization, automatic compaction, or reconnect are enabled. Existing provider and context journals remain separate until explicit reconciliation.

Physical context import deliberately excluded until a single CAS physical authority is established. Bound retrieval writer remains crate-private; it is not exposed as proof of indexing. Compaction policy/physical lineage/context payload and live provider adapters remain pending. Metadata-only regression sources imported from #1, with provider-specific tests separated from extension/physical tests. No builds, tests, real migrations or manual CI executed.

```sh
cargo test -p ai-persistence --test context_retrieval --test provider_metadata
```

## Daemon projections

Five additional read-only queries on `lab-canonical-metadata`: attachments, context, provider-accounts, provider-sessions and provider-usage. Scope-specific reads, explicit observed UTC, bounded pagination, no vault/thread/evidence refs exported. Unknown tokens serialized as null (not zero), observed values carry measured/estimated labels. Historical saved provider sessions never grant reconnect. Existing Linux lab commands, provider profiles and UI are unchanged. CLI regression sources cover query scopes, empty metadata, cursor/limit rejection and no authorization. Live adapters and populated end-to-end UI tests remain pending.
