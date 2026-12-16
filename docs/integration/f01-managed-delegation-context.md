# Canonical managed delegation and local context payload

Source #1 74bd382474c37303518c1d31ddd7de8143c68023. Reuses canonical v33–35 and v29 metadata, CAS and existing question/agent budgets. Admission chooses explicit remote-first/local-only/remote-only candidates based on exact node epoch, recent measured capacity, model and workspace/policy fences. Reservations bind dependency digests, limits and question input receipts. Lifecycle records host-reported start/stop, cancellation, verified result publication and exact supervisor review. Uncertain stops retain leases; no background process or remote transport is launched by these APIs.

Fan-in materializes ordered, accepted, bounded result/answer content, revalidates the dependency receipt at start/result, propagates blocked dependencies and supports reviewed question resume and DAG cancellation. Explicit result staging remains local-only, requires accepted exact result, and does not add context membership automatically.

Local context payload resolves latest sealed ordered members, exact workspace and attachment/delegated lineage, bounded bytes and receipt binding. No automatic provider submission or tokenizer/renderer claim. Imported eight additional managed delegation regression sources, three payload tests and restored one mixed context/attachment test. Credential broker tests deliberately deferred; actual agent process integration, UI/IPC and external provider routing remain pending.

```sh
cargo test -p ai-persistence --test nodes_delegation_memory --test context_payload --test integrated_attachments
```

No builds, tests, real migrations or manual CI executed.

## Compaction policy and anti-loop controls

Canonical policy v30 supports manual, native-requested, absolute and percentage thresholds of available input, exact model/tokenizer/template and provider capability binding, minimum measured reduction, cooldown, maximum attempts and no retry of unresolved reservations. Added delegated-result lineage to readiness checks. Three daemon queries expose policy, assessment and attempt history; offline assessment never attests idleness, never reserves or dispatches. Native/provider modes remain configuration only, local summarization executor remains pending. Three policy regressions and one CLI regression added, not run.

```sh
cargo test -p ai-persistence --test compaction_policy
cargo test -p ai-daemon --test canonical_metadata
```
