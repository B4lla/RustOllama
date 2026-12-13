# Canonical physical CAS consumers

Source #1 74bd382474c37303518c1d31ddd7de8143c68023. Reinstates the physical context text writer and local scheduler payload preflight deferred in blocks 21–22. Adds attachment and derivative import, verified read, bound indexing and chunk retrieval, plus session-local context attachment lineage. Inputs are explicit and hashed; raw CAS attachment reads remain denied, source revocation and workspace revision changes invalidate payload access. Metadata and content reference publication use the canonical leased store, not a second cache. Scheduler preflight verifies a local paused draft's reviewed digest, exact scope and workspace snapshot, prompt UTF-8 and bounds, without arming or dispatch.

Seven attachment/index/lineage regression tests and the physical scheduler payload test imported. Full prompt rendering and compaction policy still depend on delegated-result lineage; ranked retrieval and model import are deferred. Existing physical laboratory stores are not migrated automatically. No builds, tests, real migrations, manual CI or runtime operation executed.

```sh
cargo test -p ai-persistence --test integrated_attachments --test scheduled_jobs
```
