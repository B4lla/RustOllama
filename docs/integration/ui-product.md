# Native UI / product integration

Draft stacked on #30 (`31b1fd31ad026c7c5ee4da65f4e80538b948a2d8`). Selected native workbench source from #3 (`85a91415935b43850eb33bbaadf4a8c9ea36dd91`), rather than merging old root documentation or replacing product modules. #30's base includes 92 commits beyond #3's base. Context-panel preview from develop remains untouched.

## Included in first commit
- GPUI and Floem common workbench and native adapters; keep toolkit ADR open.
- Real read-only CAS inventory and existing-only Linux SQLite review (Chat, Library, Settings); add module exports and noncreating lease without replacing F03 or F01 integration APIs.
- Fixture generator updates and UI-specific ADR/performance notes. Existing F03 acquisition, references, marketplace, F01 structured history, and F16/F20 code are preserved.
- Existing explicit local workspace, Git capture, diagnostic IPC, PTY lab, planning and marketplace review flows travel with the workbench. They are not production connections.

## Product backlog (development)
- [ ] #1 / #13 / #18: canonical F01 migrations, authenticated owner/workspace/project/conversation authority and revocation; no alternative authority inside GUI.
- [ ] Chat / Library / Settings: live IPC for catalog CRUD, history pagination and streaming, preferences read/write; no fixture send.
- [x] #5 / #30: owner-bound F16 jobs metadata, first/next page, explicitly enabled in GPUI/Floem on Linux; both CLI and UI reuse the existing-only F01 read guard.
- [ ] #5 / #30: occurrences/history in UI, live authenticated IPC, enqueue/edit/cancel and notification producer after durable authority.
- [ ] #11 / #24 / #18: account lifecycle and official provider authentication, selection, sessions, streaming/cancellation with credential broker; no direct secrets in UI.
- [ ] #23 / #13: marketplace install/approval and OAuth/MCP sidecar, typed tool dispatch, download queue and F03 CAS.
- [ ] #14 / #29 / #27: node registration, transports, workspace sync, resource telemetry, scheduling and Intel diagnostics.
- [ ] #16: browser lifecycle / policy / actual WebView, not offline examples.
- [ ] #25 / #30: runtime/performance experiments and model execution status with physical receipts; no synthetic success.
- [ ] Context/subagents: authenticated ledger, compact/resume and actual supervisor dispatch; no duplicate ledger.
- [ ] Terminal / editor / Git: authorized write and command paths with review and receipts; no automatic commit/push.
- [ ] Notifications: event subscription, deduplication, persistence, reconnect, scoped errors.
- [ ] ADR-001: compare toolkits, choose after acceptance rather than selecting implicitly.

## Validation (separate)
- [ ] Resolve root and isolated UI Cargo.lock files; regenerate SHA256SUMS rather than copying stale root files.
- [ ] cargo check/test for root crates and both native manifests, Linux and Windows; features diagnostic-ipc, offline-db and manual-pty as applicable.
- [ ] Native input/IME, DPI, accessibility, close veto, scrolling, performance and physical product smoke.
No CI or compilation performed. Draft is a code integration candidate, not an accepted product. Source PRs remain open.

## Follow-up increments
- Fixed offline database review configuration methods previously attached to the wrong type; Chat, Library and Settings now use the shared View's explicit data path.
- Added F01 OfflineProjectReview (existing private lease, read-only connection, kernel UID and live scope recheck). The daemon's existing project view and new UI Jobs read use the same guard.
- Jobs: explicit startup argument, first page and next-page action, 16 records per query, cursor/count validation, cancellable/draining worker, stale result discard and localized metadata. Poll remains reachable after navigation to an unconfigured panel.
- No scheduler creation, prompt/result content, dispatch or credential read. The operator chooses a disjoint lab root; not a canonical binding or live IPC. Linux only; Windows remains pending.
- Regressions written for missing/unknown scope, lease ownership, bounded cursor, startup cancellation and navigation draining; not executed.

### Commands for later acceptance
```sh
cargo test -p ai-persistence --features tool-scope storage::offline_review
cargo test -p ai-daemon --features linux-scheduler-project-view --test scheduler_project_view
cargo test --manifest-path apps/ui-spike/common/Cargo.toml --features project-scheduler
cargo run --manifest-path apps/ui-spike/gpui/Cargo.toml --features project-scheduler -- /absolute/fixtures --project-scheduler /absolute/data /absolute/scheduler project-id
cargo run --manifest-path apps/ui-spike/floem/Cargo.toml --features project-scheduler -- /absolute/fixtures --project-scheduler /absolute/data /absolute/scheduler project-id
```
Use existing private, disjoint directories with the daemon and scheduler writers stopped. Open Jobs, read explicitly, poll, and use Next only when offered. No builds/tests run; resolve lockfiles before using --locked.
