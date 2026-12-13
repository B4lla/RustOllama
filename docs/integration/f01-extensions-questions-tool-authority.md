# Canonical extension, question and tool authority metadata

Source: #1 74bd382474c37303518c1d31ddd7de8143c68023. Reuses canonical v17, v18 and v21 tables and existing transactional live-scope lookup. Installation declarations, version history, activation, skill selection, connector account epochs, catalog TTL and exact exposure selection are metadata only. Questions use exact run/session, CAS references, partial/final answer receipts, idempotency, cancellation and bounded expiry; no actual answer content or task resume is certified. Tool policies and intent/decision/audit journals preserve exact identity, review expiry and quarantine uncertain dispatch; no invocation or grant is issued. Effective policy is available under the existing tool-scope feature, using the existing broker restriction ordering, exact workspace revision, explicit session rule and per-call review; ancestor restrictions cannot be bypassed. Connector execution remains unavailable through this evaluator.

Imported metadata regression sources, with effective-policy tests feature-gated and physical extension/connector tests deferred. Existing marketplace and tool broker execution authority remain separate pending explicit reconciliation. No builds, tests, real migrations, manual CI, installation, network or dispatch executed.

```sh
cargo test -p ai-persistence --test extension_metadata --test question_broker --test tool_authority
cargo test -p ai-persistence --features tool-scope --test effective_tool_policy
```
