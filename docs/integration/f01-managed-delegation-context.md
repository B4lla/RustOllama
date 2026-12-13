# Canonical managed delegation and local context payload

Source #1 74bd382474c37303518c1d31ddd7de8143c68023. Reuses canonical v33–35 and v29 metadata, CAS and existing question/agent budgets. Admission chooses explicit remote-first/local-only/remote-only candidates based on exact node epoch, recent measured capacity, model and workspace/policy fences. Reservations bind dependency digests, limits and question input receipts. Lifecycle records host-reported start/stop, cancellation, verified result publication and exact supervisor review. Uncertain stops retain leases; no background process or remote transport is launched by these APIs.

Fan-in materializes ordered, accepted, bounded result/answer content, revalidates the dependency receipt at start/result, propagates blocked dependencies and supports reviewed question resume and DAG cancellation. Explicit result staging remains local-only, requires accepted exact result, and does not add context membership automatically.

Local context payload resolves latest sealed ordered members, exact workspace and attachment/delegated lineage, bounded bytes and receipt binding. No automatic provider submission or tokenizer/renderer claim. Imported eight additional managed delegation regression sources, three payload tests and restored one mixed context/attachment test. Credential broker tests deliberately deferred; actual agent process integration, UI/IPC and external provider routing remain pending.

```sh
cargo test -p ai-persistence --test nodes_delegation_memory --test context_payload --test integrated_attachments
```

No builds, tests, real migrations or manual CI executed.
