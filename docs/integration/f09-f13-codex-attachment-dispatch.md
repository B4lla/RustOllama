# F09/F13 — reviewed attachment text dispatch
Source: integration/product-f24-f20 at 931e1c106d6a22ace6717e2dc1125fc11e754b31. This change connects the existing F09 export gate to the admitted Codex ActiveRun rather than introducing a second transport.

- Resolve an opaque TextRoute from the actual authenticated, ready thread; bind the account, model, native connection, run, history, policy and compaction mode.
- Compose a single prompt plus one to eight exact UTF-8 derivatives, with explicit untrusted-content separator. The full message is the review preview; the approval fingerprint binds its bytes and route.
- Require the existing F09 lease, explicit Ask approval, verified destination, fresh ACL and exact content. Recheck route before using the existing pinned send_text/send_text_auto paths. Subscription only; no fallback, retries, arbitrary RPC or automatic upload.
- Shared 64 KiB text validation, including JSON-escaping path from the existing transport. Three unit tests written for composition, ordering and total limits. Each attachment requires its own live lease and grant; one failure prevents the sole outgoing turn. Duplicate original/derivative pairs are rejected, and an in-flight RPC blocks route preparation.

Remaining development: wire trusted destination/ACL resolution to the actual F01/F18 authority in daemon, hold authority across physical dispatch, native UI full-preview confirmation and attachment picker, durable receipts, raw image modalities, Claude SDK/terminal separation. The bridge is a library integration, not yet reachable from the graphical composer. No actual provider call was made.

Validation (not run): cargo test -p ai-context-engine --features export-lab --lib; cargo test -p ai-provider-gateway --lib; cargo check -p ai-context-engine --features export-lab. Existing integration lockfile/SHA256SUMS reconciliation remains pending.
