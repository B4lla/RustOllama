# Native UI / product integration

Draft stacked on #30 (`31b1fd31ad026c7c5ee4da65f4e80538b948a2d8`). Selected native workbench source from #3 (`85a91415935b43850eb33bbaadf4a8c9ea36dd91`), rather than merging old root documentation or replacing product modules. #30's base includes 92 commits beyond #3's base. Context-panel preview from develop remains untouched.

## Included in first commit
- GPUI and Floem common workbench and native adapters; keep toolkit ADR open.
- Real read-only CAS inventory and existing-only Linux SQLite review (Chat, Library, Settings); add module exports and noncreating lease without replacing F03 or F01 integration APIs.
- Fixture generator updates and UI-specific ADR/performance notes. Existing F03 acquisition, references, marketplace, F01 structured history, and F16/F20 code are preserved.
- Existing explicit local workspace, Git capture, diagnostic IPC, PTY lab, planning and marketplace review flows travel with the workbench. They are not production connections.

## Product backlog (development)
- [ ] #1 / #13 / #18: canonical F01 migrations, authenticated owner/workspace/project/conversation authority and revocation; no alternative authority inside GUI.
- [x] Chat: offline real conversation catalog, explicit selection and history pagination with lookahead and existing owner lease.
- [x] Library: offline workspace and project catalogs, explicit selection and typed pagination; owner-scoped global/workspace/project preferences and explicit window-local application of supported values.
- [ ] Chat / Library / Settings: live IPC for catalog CRUD, history streaming and durable preferences read/write; no fixture send.
- [x] #5 / #30: owner-bound F16 jobs metadata, first/next page, explicitly enabled in GPUI/Floem on Linux; both CLI and UI reuse the existing-only F01 read guard.
- [x] #5 / #30: selected job occurrences and project generation history in UI, bounded typed cursors and revision-bound selection.
- [ ] #5 / #30: live authenticated IPC, enqueue/edit/cancel and notification producer after durable authority.
- [x] Library/Providers: owner-bound logical conversation session catalog, pagination, open/closed metadata; Library can explicitly resolve active logical session preferences. Not provider login evidence.
- [ ] #11 / #24 / #18: account lifecycle and official provider authentication, account selection, native sessions, streaming/cancellation with credential broker; no direct secrets in UI.
- [x] #23 / #30: existing-only download queue with exact F01 project/conversation scope and F17 connector/model metadata cache review; UI filters, pagination, expiry and no inferred grants.
- [ ] #23 / #13: marketplace install/approval, OAuth/MCP sidecar, canonical cache owner lifecycle, typed tool dispatch and authorized download controls.
- [x] #14 / #29 / #27: explicit local host inventory and CPU/network rate observations in Cluster/Performance; shared node contracts, no synthetic resource claims.
- [ ] #14 / #29 / #27: authenticated remote node registration, live telemetry, placement, workspace sync and Intel accelerator/runtime adapters in UI.
- [x] #16: F11 reviewed source receipt parser and bounded previous/next page navigation in Browser (digest checked on every read).
- [ ] #16: live authenticated browser lifecycle, actual WebView, navigation, model-context consent and policy-bound transport.
- [x] F03: versioned model catalog, tagged/pinned filters, bounded pagination and selected complete SHA-256 verification with cancellation, separate from runtime admission.
- [ ] #25 / #30: runtime/performance experiments and model execution status with physical receipts; no synthetic success.
- [x] Context/subagents: F15 existing-only saved run/task status and F07 historical checkpoint item/event review under canonical F01 conversation scope.
- [ ] Context/subagents: authenticated live ledger, compact/resume and actual supervisor dispatch; context storage schema remains a proposal, no duplicate ledger.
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

## Further UI integration (scheduler and chat)
- Jobs: choose a job from the current observed page and explicitly read occurrences, or request project generation history. Next is available only for the corresponding typed cursor; Read project schedules returns to jobs. Every read reacquires and rechecks the F01/F16 leases; selection is revision-bound and cleared when leaving or reading. Rejection reasons are not exposed; labels escaped and bounded.
- Chat: independent owner conversation catalog (15 rows + one lookahead within F01 max 16), explicit conversation selection, then up to 4 message previews plus one lookahead for a next cursor. Read conversation catalog returns to the first catalog page. Reading the selected chat starts at sequence zero. The startup chat remains a separate explicit read. No sending, full message rendering, or app authorization. Existing first-page library/preferences behavior preserved.
- Tests added for typed cursors, scope, selection revision and navigation reset. Written only; no compilation or CI.

```sh
cargo test -p ai-persistence offline_review
cargo test --manifest-path apps/ui-spike/common/Cargo.toml --features project-scheduler
cargo run --manifest-path apps/ui-spike/gpui/Cargo.toml --features offline-db -- /absolute/fixtures --offline-db /absolute/data workspace-id chat-id 0
cargo run --manifest-path apps/ui-spike/floem/Cargo.toml --features offline-db -- /absolute/fixtures --offline-db /absolute/data workspace-id chat-id 0
```

## Workspace catalog, appearance and refreshed product base
- Read workspace catalog independently of startup selection. Select a row and read its projects; project pages retain the exact workspace and cursor. Both catalog pages show up to 15 entries with one lookahead within the F01 limit of 16. Retired entries remain visible but their preferences cannot be applied through selection; backend scope resolution remains authoritative.
- Library can read selected workspace/project preferences; Settings can read global or startup workspace preferences. Explicit Apply observed appearance to this window uses the existing shared SetTheme/SetLocale actions, with revision and origin check and one-shot consumption. Unset values and system theme do not change the current window; no SQL write or automatic application. Existing session behavior remains unchanged.
- Regression code covers catalog page boundaries, unknown workspace, inherited project preference, stale selection and one-shot appearance; not executed.
- Merged #30 head `84e70848fadd57eb6898882b69912b8c93fed2f1` into the UI branch via two-parent merge `9d8fac224854c5df096b1548c3697b6f92f363af`: exact tree delta 103 base paths, no overlap with 86 UI paths, union verified. Node contracts, transport, workspace sync and Intel runtime code now available to future UI wiring, not yet exposed in UI. Source branch unchanged.
- Live IPC blocker verified at this base: crates/ipc/src/control.rs exposes only Ping, Status, OwnerSummary and ReplayNext diagnostic operations. Product catalog/history/preferences, scheduler and runtime requests require a separate authenticated contract and daemon dispatch; no pretending diagnostic capabilities are product APIs. Reconcile with #1/#13/#18 and avoid a second write authority. Windows integration remains open.

## F11 reconciliation and local resource observation
- Merged #30 head `4bec9fd03a8c6002ecf6244c2ade25d66bb1d3dc` through `e799505`: 154 changed base paths, 69 identical overlapping paths, 12 divergent overlaps reconciled and 73 nonoverlapping paths imported. Preserved scheduler/catalog/preference changes, added BrowserSessionScope export and browser review module/startup wiring, retained the newer upstream browser backend. Tree delta checked statically, not compiled.
- Both native candidates forward opt-in `local-resources`. Cluster/Performance exposes Measure this computer / Poll / Cancel. Reuses `ai-node-contracts::inventory::local_inventory`, `resources::observe` and `resources::delta`; two local observations separated by about 250 ms, cancellation between sleep steps, bounded display of 16 interface rates. No background polling, remote network requests, hardware reservation, placement, or process start. Linux memory/cgroup/aggregate CPU/network supported by existing contract; Windows reports unsupported observations as unknown (OS/arch/logical parallelism and x86 feature detection remain available). No GPU/NPU adapter or hidden-limit guarantee.
- Browser receipt review uses the existing F11 parser and exact configured SHA-256 for each independent page. Previous/next are revision-bound, page size 16; mutated receipt rejected. No URL fetch, executable HTML, authenticated origin or model-context grant. `--browser-review <absolute-receipt> <sha256>` comes after planning/service review, before offline DB, scheduler and diagnostic suffixes.
- Written regressions for explicit local read, cancellation, stale completion and receipt paging/digest changes; not executed. Product IPC for remote nodes and live browser remains pending.

```sh
cargo test --manifest-path apps/ui-spike/common/Cargo.toml --features local-resources local_resources
cargo test --manifest-path apps/ui-spike/common/Cargo.toml --features local-resources service_review
cargo test --manifest-path apps/ui-spike/common/Cargo.toml browser_review
cargo run --manifest-path apps/ui-spike/gpui/Cargo.toml --features local-resources -- /absolute/fixtures
cargo run --manifest-path apps/ui-spike/floem/Cargo.toml --features local-resources -- /absolute/fixtures
```

## Logical sessions and model catalog
- With existing `--offline-db`, Library and Providers expose the persisted logical session catalog (15 rows + one lookahead), ID, conversation and creation/close metadata. Library can resolve session preferences for a selected logically open row, rechecked by F01; Providers keeps the declared contract review as a separate source. No provider account identity, OAuth/login, quota or process status can be inferred.
- F18 host `Service::account_inventory` requires the existing verified broker/vault and owner. Codex `Journal::list_accounts` requires a published anchor and trusted protection; do not open a competing journal or expose raw credentials from GUI. Live account list, login/logout, selection and native session lifecycle remain blocked by the canonical host/IPC boundary.
- Existing `--model-store-view` now additionally configures a reference catalog in Models: all/tagged/pinned filters, eight rows per page, reference-head checked between pages, bounded escaped names and tags, pin/hold/history flags. Source label discarded before UI publication. Model verification is explicit for selected size-matching blobs up to 32 GiB; same existing-only CAS lease and streaming SHA-256, cooperatively cancellable every read chunk. No initialization, mutation, activation or inferred runtime fit. A verification receipt is a point-in-time hash/size check, not publisher authentication or load authorization.
- Tests written for session pages, source separation, model catalog filters/selection, changed head, corruption and cancellation. No compilation or CI performed. Existing legacy stores without a reference journal can still use the basic inventory; reference catalog may reject them.

```sh
cargo test -p ai-persistence offline_review
cargo test -p ai-model-store inventory
cargo test --manifest-path apps/ui-spike/common/Cargo.toml model_catalog_review
cargo test --manifest-path apps/ui-spike/common/Cargo.toml --features offline-db service_review
cargo run --manifest-path apps/ui-spike/gpui/Cargo.toml -- /absolute/fixtures --model-store-view /absolute/store
cargo run --manifest-path apps/ui-spike/floem/Cargo.toml -- /absolute/fixtures --model-store-view /absolute/store
```

- Synchronized #30 migration-13 head `a3bdccad84fa5f66a637c55b423618d07565ae06` with merge `47e086d`: 23 changed base paths, 2 shared persistence files reconciled by preserving canonical schema-13 storage and adding the existing offline review exports. Exact nonoverlapping tree changes checked; no migration actually run. Further F01 migration/authority work remains pending.

## Saved delegation status and historical context checkpoint
- Synced #30 restore-audit head `b633715` via `7efe697` (8 disjoint paths). F01 existing-only project lease now also resolves a conversation and active project, then rechecks scope before closing. F15 StatusQuery reads only an existing catalog and lock. No new journal/authority.
- Opt-in Linux `agent-status` reuses ai-daemon's library StatusQuery under the F01 conversation lease. Explicit read, poll and cancel; 32 runs per index page, selection, 8 tasks per detail page. Typed projection checks query correlation, bounded rows, source/terminal status, duplicate tasks and resource accounting. CPU/RSS and reported tokens only when observed; no live progress, result bodies or launch. Planning review stays a separate source. This feature deliberately pulls in the existing daemon library; the default UI does not acquire that dependency.
- Opt-in Linux `context-checkpoint` accepts an already saved F07 Record byte file with independently supplied revision and SHA-256, canonical F01 chat scope, existing private directory. The decoder uses historical declared binding/budget to validate structural consistency; does not treat them as current policy or a trusted live head. Returns only sanitized metadata, category counts, 8 items/events per UI page, historical before/after token counts, no recovered session or content/grants. Live tokenizer occupancy is unknown. No restore, undo, compaction, or context schema creation. No automatic file export or current checkpoint discovery; this is a historical review adapter, not the live context panel.
- Controls are shared by GPUI and Floem and use revision-bound actions; changing panel clears snapshots and cancels pending operations. Existing plans remain separate and do not imply authority. Tests written; no compilation, tests or CI executed.

```sh
cargo test -p ai-persistence --features tool-scope offline_review
cargo test -p ai-context-engine --test selection checkpoint_review
cargo test --manifest-path apps/ui-spike/common/Cargo.toml --features agent-status,context-checkpoint service_review
cargo run --manifest-path apps/ui-spike/gpui/Cargo.toml --features agent-status,context-checkpoint -- /absolute/fixtures --agent-status /absolute/data /absolute/catalog chat-id --context-checkpoint /absolute/data chat-id /absolute/checkpoint.json REVISION SHA256
cargo run --manifest-path apps/ui-spike/floem/Cargo.toml --features agent-status,context-checkpoint -- /absolute/fixtures --agent-status /absolute/data /absolute/catalog chat-id --context-checkpoint /absolute/data chat-id /absolute/checkpoint.json REVISION SHA256
```

- Synchronized #30 schema-14 scoped CAS head `e6c7ff8f0d16332b886b086480ddb080da26b103` via `6b51d17` (18 base paths, one divergent storage file reconciled with the existing offline review export). Schema 14 does not integrate the F07 checkpoint schema. No migration executed.

## Download queue and marketplace metadata
- Linux opt-in `download-review`: Models shows durable F03 download jobs and separately observed transfer ledger/partial length, 16 rows per page, exact project or chat scope resolved through F01. A private read-only CAS connection under the existing exclusive lock checks schema 10 and integrity. Does not create a lock, initialize or migrate; rejects rollback journal. No URLs, requests, auth headers, global usage or raw plan. Recorded running claim is not proof of a live worker; partial size is not a hash receipt, recorded publication is not a new verification. Reconciliation gaps displayed, never silently repaired. No ETA, speed, physical reservation, enqueue, pause/resume, cancel-job or network; Cancel only cancels observation.
- Linux opt-in `marketplace-cache`: existing standalone F17 cache file with explicit cache-owner digest (not a canonical F01 identity mapping). Private directory/file, exact two-table cache shape, no SQLite companions, read-only connection, bounded file, owner and payload digest checks, source stamp rechecked after read. Existing strict F17/F03 decoders reused for inert connector/model rows. Studio: remote HTTP or declared read-only filters, exact seed setup blockers. Models: declared vision/tools filters, architecture/quantization/context/size. Eight rows per page, TTL preserved and expiry at read time; no implicit install, live provider, local availability, marks, trust or credentials. Raw endpoints and acquisition data not projected. Canonical owner mapping and live cache publication remain backend tasks.
- Existing inventory/metadata lab and new sources use distinct controls; shared revision/cancellation clears stale observations. No tests run. Source ordering: context checkpoint, download review, marketplace cache, diagnostic suffix.

```sh
cargo test -p ai-model-store --features shared-cas-lab --test shared_files download_review
cargo test -p ai-model-store --test marketplace inspect_cache
cargo test -p ai-tool-broker --test marketplace_catalog inspect_cache
cargo test -p ai-persistence offline_review
cargo test --manifest-path apps/ui-spike/common/Cargo.toml --features download-review,marketplace-cache service_review
cargo run --manifest-path apps/ui-spike/gpui/Cargo.toml --features download-review,marketplace-cache -- /absolute/fixtures --download-review /absolute/data /absolute/cas project project-id --marketplace-cache /absolute/cache.sqlite OWNER_SHA256
cargo run --manifest-path apps/ui-spike/floem/Cargo.toml --features download-review,marketplace-cache -- /absolute/fixtures --download-review /absolute/data /absolute/cas chat chat-id --marketplace-cache /absolute/cache.sqlite OWNER_SHA256
```

- Synchronized #30 schema-18 head `5a5e01cb7cd7a463fb9c398e6399047be8c901ba` via `66a6d91` (23 base paths, one divergent storage file reconciled). F01 migrations 15–18 add model/workspace revisions, scheduler metadata, question broker metadata and tool authority journal. Canonical migration code retained with both offline review exports. This is schema integration, not proof that the IPC handlers or GUI writes exist. No migration executed.

## F01 question and tool-intent history
- Existing Linux `offline-db` now reads schema-17/18 metadata through the same existing-only read lease. Owner UID, exact nondeleted conversation, logical session and matching run-session binding checked. Canonical question/tool integrity queries reused. 15 rows plus lookahead, ordered keyset cursors; independent observations, no full snapshot guarantee across pages.
- Chat: saved questions, recorded pending questions, saved tool intents, recorded pending tool intents. Select a row to read answer-version or call-event history; includes recorded deadlines, blocker count, approval decision/expiry and evidence presence only. No raw spec/answer, actor, args, targets, evidence hashes, idempotency keys, effective policy calculation or credentials. Pending is stored state, not actionable or live. A recorded approval is not current authority. No answer form or approve/deny/resume controls until canonical authenticated product operations exist.
- Requests use the selected displayed chat, not a silent fallback to the startup chat when a different conversation is displayed; returning to history preserves that conversation. Tests written for 17+1 scoped rows, pending filtering, answer completion, unknown dispatch outcome and cross-chat denial; UI scope/selection and revision tests. No execution/compilation/CI.

```sh
cargo test -p ai-persistence offline_review::tests::authority_history
cargo test --manifest-path apps/ui-spike/common/Cargo.toml --features offline-db service_review
cargo run --manifest-path apps/ui-spike/gpui/Cargo.toml --features offline-db -- /absolute/fixtures --offline-db /absolute/data workspace-id chat-id 0
cargo run --manifest-path apps/ui-spike/floem/Cargo.toml --features offline-db -- /absolute/fixtures --offline-db /absolute/data workspace-id chat-id 0
```

- Synchronized #30 schema-22 head `432b4096e330dec8479ef15d45d57415a7305e92` via `4eef92f` (15 changed base paths, one divergent storage file reconciled). F01 migrations 19–22 integrate context ledger, attachment/retrieval metadata, extension catalog and provider-account epochs/sessions/turn/usage metadata. These are canonical schema declarations, not yet authenticated product adapters. Existing offline review, marketplace cache and authority exports retained; no migration actually run.

## F01 provider account and usage history
- Synced #30 at `95b3980` via `92bc3d1` (28 base paths; storage export reconciliation). Canonical migrations 23–32 retained: nodes, delegation/memory, workspace sync, test jobs, model weight bindings, retrieval/context attachment bindings, compaction policy and connector schema/call bindings. No migration executed.
- Existing Linux `offline-db` now exposes F01 v22 provider history in Providers: exact (account ID, epoch) keys, all/unrevoked filters, provider and billing kind, binding/revocation time, latest capability revision/adapter/expiry, bound logical sessions, turns and individual usage receipts. Each query validates canonical provider metadata integrity, owner UID and exact parent chain; sessions from deleted conversations excluded. Fifteen rows plus lookahead; parent navigation and typed cursors; independent observations across pages. No credential/thread/turn/evidence refs, capability hashes or provider calls. No aggregate token/spend totals (receipts may overlap), current quota, login state or current capability inferred. No account switching, revocation or native launch. Existing logical sessions/contract review remain separate sources.
- Tests written for revoked and subsequent epochs, cross-epoch rejection, receipt pagination, unknown vs measured values, redaction and UI action boundaries. No compilation or tests run.

```sh
cargo test -p ai-persistence offline_review::tests::provider_history
cargo test --manifest-path apps/ui-spike/common/Cargo.toml --features offline-db service_review
cargo run --manifest-path apps/ui-spike/gpui/Cargo.toml --features offline-db -- /absolute/fixtures --offline-db /absolute/data workspace-id chat-id 0
cargo run --manifest-path apps/ui-spike/floem/Cargo.toml --features offline-db -- /absolute/fixtures --offline-db /absolute/data workspace-id chat-id 0
```

- Synced #30 at `931e1c1` via `7fc5586` (29 base paths, one divergent storage file reconciled with native UI reader exports). F01 migrations 33–44 include delegation placement/inputs/workflow, workspace manifest/receive/authority, managed test lifecycle, credential broker, CAS quota/retention, project names, conversation titles and credential journal. Canonical migration code retained; schema presence is not authenticated runtime authority. No migration executed.
- `7a5ecaf`: existing owner-scoped Chat and Library pages read saved conversation titles and project display names from F01 v42/v43, with bounded label validation/escaping and ID fallback. Canonical IDs, cursors and selections unchanged. Metadata only; no rename operations. Extended regression source, not executed.

## Canonical named catalog and project-to-chat navigation
- `756b4e7`: reconciled #30 `25cec0b` (16 changed base paths, three divergent UI/persistence paths) with canonical F01 named conversation/project APIs. Existing UI pagination, provider and authority projections preserved. Catalog names/titles now use canonical typed rows instead of per-row SQL; selected chat outside the initial list still has one exact title lookup. Canonical rename/named-create CLI available upstream, but no GUI write path added.
- `a381c91`: Library can browse workspaces, select an active project, request its exact conversation page (15 plus lookahead), return to workspace projects, select a conversation and explicitly open Chat. The same read worker uses the canonical conversation ID, never a title. Project/owner/workspace membership, nondeleted chat and cursor order checked. Project binding is immutable; deleted conversation is rejected when opened. Retired projects cannot be opened. Initial Chat conversation catalog stays owner-wide, selected chat remains explicit. No filesystem access, permission, mutation or provider execution inferred.
- Regression sources cover paging, foreign principal, unbound/other-project and deleted conversations, retired project, stale revision, exact selection across panel navigation, title escaping. No execution/compilation/CI.

```sh
cargo test -p ai-persistence offline_review::tests::project_conversation_page
cargo test --manifest-path apps/ui-spike/common/Cargo.toml --features offline-db project_navigation
cargo run --manifest-path apps/ui-spike/gpui/Cargo.toml --features offline-db -- /absolute/fixtures --offline-db /absolute/data workspace-id chat-id 0
cargo run --manifest-path apps/ui-spike/floem/Cargo.toml --features offline-db -- /absolute/fixtures --offline-db /absolute/data workspace-id chat-id 0
```

## Canonical F01 APIs and saved provider recovery state
- Synced #30 at `a1a1cff` via `c9b609e`: 23 changed base paths, one divergent persistence export file reconciled. Includes canonical context/retrieval, CAS, revision, provider session and scheduler APIs. No product mutation or migration executed.
- Providers uses the canonical saved session inspector for every session on the bounded page and for parent sessions in turn/receipt views. Exact owner, account ID/epoch, provider, session, capability revision and binding timestamp checked. One local wall-clock observation per request. Seven distinct states (saved, closed, revoked, expired, changed, not yet observed, unavailable) rendered in both locales. Opaque thread reference stays inside persistence. Historical state only, not a successful login or permission to resume, reconnect or dispatch.
- Regression sources extend revoked epoch/parent and redaction checks; all seven bilingual labels distinct. Not compiled or executed.

```sh
cargo test -p ai-persistence offline_review::tests::provider_history
cargo test --manifest-path apps/ui-spike/common/Cargo.toml --features offline-db provider_recovery_tests
```


## Canonical extension inventory in native settings and library
- Synchronized #30 at `b93be87` via `6116acd`: 14 upstream paths, one divergent persistence export file reconciled; both offline review exports and canonical extension/question/tool authority APIs retained.
- Existing Linux `offline-db`: Settings explicitly reads global or configured startup workspace installation declarations; Library reads the selected nonretired workspace/project only. Exact-scope F01 list_extensions, 15 records per page, typed scope and cursor retained. No session-scope list or inherited catalog assumed.
- Shared native workbench shows kind, recorded latest revision, activation version, active revision or retirement timestamp. No manifest contents, origin/review refs, credentials, effective tools, package install, activation mutation or consent. Existing marketplace and contract sources remain separate. Read cancellation and stale selection follow the existing worker/revision handling.
- Written persistence and UI regression sources for pagination, scope isolation and control gating. No CI, build, migration or test executed.

```sh
cargo test -p ai-persistence extensions_review_preserves_scope_and_cursor
cargo test --manifest-path apps/ui-spike/common/Cargo.toml --features offline-db extensions_are_exact_scope_and_do_not_grant_actions
```


## Canonical project test and memory metadata
- Synchronized #30 at `16a7dff` via `7e3e9b3`: 11 upstream paths, one divergent persistence export file reconciled; both offline review exports and canonical node/delegation/memory/sync/test APIs retained.
- Linux `offline-db`: Library explicitly selects a nonretired project from its exact workspace catalog, then reads F01 test job declarations (15 per page) or project memory metadata (15 per page). No standalone journal or second authority; existing private DB lease and canonical owner/scope checks reused.
- Test job rows show profile and workspace revisions, recorded state, deadline, attempt/result presence, not commands, logs or verified success. Memory rows show current recorded consent revision, kind, timestamps, pin and revision only; artifact IDs/hashes and evidence not passed to UI. UTC sampled locally each read, future consent not used, expiry applied by canonical query. Next page carries exact consent revision; changed/disabled revision rejects the stale cursor. No fallback to old epochs. Each page is an independent observation.
- No mutation, test launch/cancel, memory content, model injection, consent grant, remote node or physical execution. Shared worker uses revision/cancellation controls. Written persistence/UI regressions; no CI/build/migration/test executed.

```sh
cargo test -p ai-persistence project_metadata_review_keeps_scope_and_memory_epoch
cargo test --manifest-path apps/ui-spike/common/Cargo.toml --features offline-db project_tests_and_memory_require_exact_selected_project
```


## Canonical node and delegation review
- Synced #30 at `7e55697` via `9536720`: 14 upstream paths, two divergent persistence export files reconciled with physical CAS and backup guards intact.
- Cluster reads latest recorded node epochs (15 rows), selects exact epoch, reads eligible sealed inventory with capacity observations and device/domain mapping, and pages all-epoch recorded resource reservations (15 rows). Changed latest epoch rejects stale selection. Expiry is not release; no live pairing, probing, reservation, scheduling or release. Local measurements remain independent. Boot IDs, capability hashes, work refs and evidence are omitted from projections.
- Chat and Agents read conversation-scoped delegation budget run catalogs and exact session/run task pages; Agents uses the explicitly configured conversation, Chat uses the currently displayed conversation. Shows stored state, budget tokens, deadlines, dependencies and seals only. No live execution, actual usage, attempt launch or authority. The F15 laboratory source remains independent.
- Existing Linux offline lease and shared worker/revision/cancellation. Written regression sources; no build, migration, tests or CI run.

```sh
cargo test -p ai-persistence distributed_review_fences_node_epochs_and_chat_scope
cargo test --manifest-path apps/ui-spike/common/Cargo.toml --features offline-db,local-resources,agent-status distributed_controls_keep_sources_and_epochs_separate
```


## Canonical sync and saved inventory
- Reconciled #30 at `e0ae7fb` via `a1bb628`: 14 upstream paths, three overlapping paths reconciled, GGUF import, ranked retrieval and initial inventory retained along with prior UI navigation and names.
- Library explicitly selects a live project for root revision metadata, or a live workspace for snapshot leases and patch review state. Redacts root identity/policy hashes; shows recorded transfer receipt, expiry versus release, base/result revision and patch status; no physical path, file bytes, patch execution or authorization inferred. Each page keeps exact scope and cursor, 15 rows.
- Dedicated saved attachment pages use selected exact scope (workspace/project/session), including revocation and media/bytes; saved model binding pages use the full id/revision cursor. No payload or digest displayed; no verification, model activation, retrieval or attachment export. The first-page Library overview remains available.
- Written persistence and UI regressions; no build, migration, tests or CI run.

```sh
cargo test -p ai-persistence sync_review_redacts_roots_and_preserves_exact_workspace
cargo test --manifest-path apps/ui-spike/common/Cargo.toml --features offline-db sync_and_inventory_controls_preserve_scope_and_cursor
```


## Canonical context ledger and compaction policy
- Reconciled #30 at `62e0aa6` via `9a35985`: 23 upstream paths, one divergent exports file reconciled; includes managed delegation, physical context, workspace sync/testing and node authority APIs.
- Context selects an open logical session from the owner catalog, reads canonical sealed revisions, displays stored token observation, input capacity, occupancy, parent/change, and members/pins with 15-entry pages. Exact revision retained across pagination even if a newer revision appears; explicitly load latest or parent. No content or receipt hashes in projection.
- Reads current compaction policy, provider-bound declaration, threshold/cooldown/attempt limits, and conservative assessment only for latest revision. Always passes idle=false and manual=false; no execution or provider capability inferred. Historical ledger and F07 checkpoint remain separate. Provider action match explicitly rejects other panels.
- Existing diagnostic IPC remains limited to Ping/Status/OwnerSummary/ReplayNext; no product mutation or credentials through it. Written regression sources; no build, migration, tests or CI run.

```sh
cargo test -p ai-persistence context_review_preserves_revision_and_never_assumes_idle
cargo test --manifest-path apps/ui-spike/common/Cargo.toml --features offline-db context_controls_keep_exact_session_and_revision
```


## First dedicated local-owner history IPC
- Reconciled #30 at `ef02dcd` via `4ab20df`: 15 paths including physical skills, connector bindings and credential broker; two exports/visibility overlaps reconciled.
- Separate Linux `history-v1.sock`, private directory and both peers verified by kernel UID, explicit one-live-chat operator grant, existing exclusive Instance lease. No product application authentication or hostile same-UID isolation claimed. One request at a time; bound frames, version, operation, scope, payload and reply. No caller UID, arbitrary assistant write, delete, provider call or tool operation.
- Read 4 messages plus lookahead; append user text through canonical transactional idempotent API, timestamp from host. A missing reply or unavailable write does not establish outcome; retry explicitly only with the same message ID and exact body. No automatic replay. Admitted dispatch drains before reply deadline or signal stop. Existing diagnostics unchanged. Stale history socket fails closed; no automatic unlink.
- Foreground opt-in lab, not a multipurpose daemon. CLI client available; native composer integration and Windows/application authorization remain pending. No builds/tests/migrations/CI executed.

```sh
cargo run -p ai-daemon -- lab-serve-history /absolute/private/data chat --confirm-local-owner
# Other terminal, existing chat and explicit stable message id:
printf 'hello' | cargo run -p ai-daemon -- lab-history-append /absolute/private/data chat msg-1 --confirm
cargo run -p ai-daemon -- lab-history-read /absolute/private/data chat 0
cargo test -p ai-ipc history::tests
cargo test -p ai-daemon exact_grant_and_idempotent_append
```


### Native history IPC consumer
- Both GPUI and Floem forward the opt-in Linux `history-ipc` feature. Append `--history-ipc /absolute/private/data chat` to normal UI startup arguments. Explicit Chat controls fetch first/next pages using the daemon, not a second DB lease. Cursor stays bound to configured chat; cancellation discards stale results; escaped bounded previews. No automatic fallback or composer write yet.
- Written projection and controls regressions (not executed):

```sh
cargo test --manifest-path apps/ui-spike/common/Cargo.toml --features history-ipc history_client_escapes_payload_and_fences_cursor
cargo test --manifest-path apps/ui-spike/common/Cargo.toml --features history-ipc history_ipc_controls_require_explicit_source_and_chat_panel
```


### Native composer save-only outbox
- Merged #30 at `e23cde8` via `031f83b` (18 paths, two exports reconciled), retaining encrypted synthetic fixture backup/isolated restore and prior UI exports. Not production backup.
- Both native workbenches can stage the actual composer body after a successful explicit daemon history read, check the exact composer generation/revision at stage, freeze destination/body/random 128-bit message ID, review escaped text, then explicitly confirm save-only. No provider route, context reference, attachment or tool is sent.
- Separate in-memory write outbox survives panel navigation, retains exact request until receipt, and does not cancel admitted writes or discard uncertain outcomes. Explicit retry reuses ID/body; no automatic retry or fallback. Acknowledgement prevents re-staging unchanged composer token; draft is not silently cleared. Closing process loses pending retry state (durable client outbox still pending). Read history again after receipt to inspect persisted message.
- Written regression source; no compilation, tests, migration or CI execution.

```sh
cargo test --manifest-path apps/ui-spike/common/Cargo.toml --features history-ipc frozen_outbox_preserves_identity_and_refuses_uncertain_discard
```


### Opt-in durable composer journal
- Reconciled #30 at `b9e5222` via `8a1e3a8`, ten upstream paths. Preserved richer redacted paginated provider API instead of duplicate first-page types; default Providers Read now uses canonical accounts when DB configured. Canonical CAS CLI and available lock edges included.
- Append `--history-ipc /absolute/private/data chat --durable-outbox /absolute/private/client-journal` to normal UI startup. Both directories must exist, be owner-private and disjoint. Explicit opt-in; pending confirmed text is **unencrypted** in a 0600 file; default remains memory-only. One cooperating client locks the journal with fs2, verifies directory identities and bounded checksum envelope, syncs file and directory before dispatch. No automatic replay. On restart pending record becomes uncertain with exact same chat/ID/body; manual retry gets canonical idempotent receipt, explicit acknowledgement removes record and syncs directory. Acknowledgement failure blocks new staging. Staging left by a crash fails closed; inspect offline, no silent removal. No hostile same-UID isolation or restore-generation binding claimed; do not reuse across restored DB generations.
- Written journal regressions; new optional fs2 edge in native manifests requires lockfile resolution later. No builds/tests/migrations/CI executed.

```sh
cargo test --manifest-path apps/ui-spike/common/Cargo.toml --features history-ipc journal_reopens_exact_request_and_blocks_wrong_chat_or_concurrent_client
cargo test --manifest-path apps/ui-spike/common/Cargo.toml --features history-ipc journal_rejects_staging_and_corrupt_record
```


### Explicit history lifecycle grant
- Merged #30 `46c8491` through `bd8ca72`: seven disjoint files, canonical provider host, usage batches and session fences. No actual provider transport invoked.
- New optional one-chat admin grant `--confirm-chat-admin` on history daemon. Existing `--confirm-local-owner` cannot describe/create/rename/delete; no caller UID or cross-chat grant. Describe exposes only exact state (absent/live/deleted), title and last message sequence. Create named only from absent (never resurrect tombstone); rename/delete require explicit confirmation and exact observed title/state/last sequence, checked by serialized daemon under Instance lease. Logical deletion only. On reply loss describe again; no automatic replay. CLI wired, native management controls still pending. Same-UID laboratory, not hostile-process isolation.
- Written wire/daemon regressions; no builds/tests/migrations/CI executed.

```sh
cargo run -p ai-daemon -- lab-serve-history /absolute/private/data new-chat --confirm-chat-admin
cargo run -p ai-daemon -- lab-history-describe /absolute/private/data new-chat
printf 'First' | cargo run -p ai-daemon -- lab-history-create /absolute/private/data new-chat --confirm
printf 'Second' | cargo run -p ai-daemon -- lab-history-rename /absolute/private/data new-chat First 0 --confirm
cargo test -p ai-ipc admin_requires_explicit_review_and_rejects_wrong_receipt
cargo test -p ai-daemon admin_grant_fences_tombstone_and_stale_review
```


### Native lifecycle review controls
- Both UI candidates share Chat controls to explicitly describe the daemon-granted chat, stage create/rename using a dedicated single-line title editor, or stage logical deletion. The admin grant is validated by the daemon; local observation is not permission. Freeze exact expected state and title; confirm separately, never auto-retry. Pending saves block lifecycle writes and vice versa; state persists across panel navigation, but not process restart. After an uncertain response, describe again rather than infer success. The title editor is independent from message text; bounded to 256 UTF-8 bytes, rejects control characters and newlines, uses canonical title validation at staging and a distinct generation/revision token. It supports Unicode edits, selection, clipboard, undo/redo and per-destination in-memory parking. The frozen review is unchanged by later edits; editing is disabled during pending writes or lifecycle review. Hidden title drafts also participate in tab indicators, window-close review and checkpoint blocking. The explicit local list remains the grant boundary; no dynamic grant discovery, Windows transport or product authentication.
- Regression written (not executed): `cargo test --manifest-path apps/ui-spike/common/Cargo.toml --features history-ipc admin_stages_only_observed_state_and_freezes_title`.


### Scoped appearance IPC
- Merged #30 `c3b73ec` via `ea7c7bb`: six disjoint paths, native provider auth reconciliation and persistence fences (not a live login).
- Linux opt-in `lab-serve-preferences <dir> <global|workspace|project|session> <id> --confirm-scope`, separate private socket and exact grant, same exclusive canonical Instance lease, so cannot serve history concurrently in the same store yet. Only theme/language read/set/clear. Receipt verifies scope/key/value/source. Explicit confirmation and prior resolved value/source comparison under serialized host; clear removes exact override, not inherited parent. No automatic replay, credentials or arbitrary settings. Same-UID laboratory only.
- Written wire and daemon regressions; no builds/tests/migrations/CI executed.

### Native preference controls
- Shared GPUI/Floem feature `history-ipc`: append `--preferences-ipc /absolute/private/data workspace w` (or global/global, project, session) as final startup arguments. Explicit Settings controls inspect theme or language, stage typed overrides or clear an own override, confirm/cancel separately and poll receipt. Inherited source and effective value remain visible; clearing inherited parent values is disabled. A failed response requires a fresh read. Navigation does not cancel the separate worker. No automatic application to current window; no other settings, account secrets, multi-service host or Windows transport added.
- Written regressions, not executed:

```sh
cargo run -p ai-daemon -- lab-serve-preferences /absolute/private/data workspace w --confirm-scope
cargo test -p ai-ipc preference_wire_fences_scope_and_confirmation
cargo test -p ai-daemon preferences_grant_preserves_inheritance_and_rejects_stale_review
cargo test --manifest-path apps/ui-spike/common/Cargo.toml --features history-ipc preference_review_preserves_scope_and_inheritance
```


### Combined history and appearance host
- Merged #30 `cc0ee56` via `395a5b7` (three disjoint paths; Claude canonical authentication integration, no login executed).
- New opt-in Linux `lab-serve-workbench <dir> <chat> <scope-kind> <scope-id> --confirm-scopes` (or explicitly `--confirm-scopes-chat-admin` for lifecycle grant). Validates both grants before binding, holds one Instance/lease, retains separate private sockets and serializes database operations across them. Unbiased endpoint admission, shutdown prioritized between requests; admitted writes drain. Partial bind unwinds only its own socket. No implicit grant expansion, new provider dispatch or application authentication. Old standalone commands still supported, not concurrently on the same store. One request at a time; a slow peer can delay the other bounded I/O. No stale socket auto-removal.
- Socket integration regression written, not executed: `cargo test -p ai-daemon combined_host_serves_both_sockets_under_one_lease`.

### Apply persisted appearance to the current window
- Settings exposes an explicit Apply action for a successfully observed or receipted light/dark theme or English/Spanish language (including inherited values). Uses existing shared native SetTheme/SetLocale actions; does not write another preference, auto-apply on startup, apply unsent drafts, or invent an OS theme. Unset/system remain intentionally unavailable for application. The same combined host can serve both UI consumers; place `--history-ipc ...` before the final `--preferences-ipc ...` group, with optional durable outbox in the history group.

```sh
cargo run -p ai-daemon -- lab-serve-workbench /absolute/private/data chat global global --confirm-scopes
cargo test --manifest-path apps/ui-spike/common/Cargo.toml --features history-ipc preference_review_preserves_scope_and_inheritance
```


### Bounded multi-chat authority
- Reconciled #30 `ba0b79a` via `a8b0744`: seven paths, two UI overlaps. Kept existing exact-epoch paginated provider selection and added selected-row guidance instead of the narrower first-page selector; OAuth controller included, no authentication executed.
- Combined host now accepts an explicit comma-delimited list of 1–16 distinct chat IDs. All grants are validated before binding. No wildcard, automatic discovery or access to other owner chats. Read/append and optional lifecycle writes use the exact requested grant, and preferences remain separately scoped. Single-chat CLI syntax is backward compatible. Tests written for parser and cross-chat isolation, not executed.

### Native multi-chat target selection
- Supply the same explicit comma-separated list to daemon and UI (the client list is not proof of authority). Previous/Next controls switch the exact target in Chat, invalidate old response/cursor/admin state and composer generation/undo history. Switching parks the exact previous destination's composer in window-local memory (text, selection, undo/redo, requested route/context/toolset) and restores only the newly selected destination's composer. Active composition, prepared/clear review, pending read/save or unresolved admin write still blocks switching. The generation changes and acknowledged save revision is rebound only to its own destination; stale controls are rejected. Window-close review and navigation checkpoint blocking include hidden drafts. No automatic transfer, sending, fallback, disk persistence or new-window cloning of drafts. One selected target at a time using a native tab strip or Previous/Next. Both adapters show escaped exact configured IDs, selected marker and `*` for a draft, with keyboard activation and disabled state. Direct selection uses the bounded configured index plus service revision, not a title or a new grant. Refreshing the same composer cannot re-enable an already acknowledged draft revision. The optional durable journal now works with the explicit multi-chat list. It remains a single outstanding confirmed request shared across the list, not independent per-chat draft tabs. On restart the record's exact chat is selected only if it is still in the configured grants; an absent grant, invalid record, directory mismatch or incomplete staging blocks startup. Changing targets requires an idle outbox and an empty journal, preserves durability and clears the previous composer token. No automatic replay or cross-chat transfer. Use `--history-ipc /absolute/private/data a,b --durable-outbox /absolute/private/client-journal`. The daemon still checks its own grants on each request.

```sh
cargo run -p ai-daemon -- lab-serve-workbench /absolute/private/data a,b global global --confirm-scopes
# Append to normal UI startup arguments:
# --history-ipc /absolute/private/data a,b --preferences-ipc /absolute/private/data global global
cargo test -p ai-ipc bounded_chat_grants_reject_wildcard_duplicates_and_overflow
cargo test -p ai-daemon multiple_chat_grants_do_not_expose_unlisted_conversations
cargo test --manifest-path apps/ui-spike/common/Cargo.toml --features history-ipc multi_chat_config_preserves_exact_target_and_blocks_journal_combo
cargo test --manifest-path apps/ui-spike/common/Cargo.toml --features history-ipc history_switch_invalidates_old_revision_and_preserves_exact_destination
```


### Native Codex authentication intent consumer
- Merged #30 `9a5b110` via `b3a7a8f`: seven paths, two additive IPC overlaps reconciled. Includes redacted provider-auth-v1 and canonical onboarding dispatch/independent Confirmation contract, not a running launcher.
- Both native UIs use `--provider-auth-ipc /absolute/private/data attempt-id account-id` as the final startup group (after history/preferences if configured). Providers explicitly reads exact pinned attempt/account, shows phase/revision/allowed steps/pending intent/published epoch, stages and submits proposal or withdrawal using exact observed revision. Reply correlation checks sequence, pinned identity and monotonic revision; unknown outcome requires fresh status, never retries automatically. Nine proposed actions are requests only, not login, logout, browser launch or approval. No secrets, URLs, credentials or selection authority exposed. Separate from saved account catalog and fixtures. Host launcher/independent human authorization and live transport still pending; Linux feature history-ipc.
- Regression written, not executed: `cargo test --manifest-path apps/ui-spike/common/Cargo.toml --features history-ipc auth_intents_require_exact_pin_review_and_fresh_receipt`.


### Hosted Codex intent discovery and reconciliation
- Merged #30 `4eec7a5` via `04f2d65`: terminal-challenge HostedLogin, canonical revocation/broker fences, conservative Reconcile, Instance directory accessor. Resolved duplicate UI implementation by retaining the stronger reviewed client instead of importing provider_auth_view.rs; hid synthetic provider controls/rows in auth mode. No live auth executed.
- Both Linux native IPC features (diagnostic-ipc or history-ipc) now accept the upstream-compatible final `--provider-auth-dir /absolute/private/data` to discover the random attempt/account from HostedLogin. Discovery is status-only; explicitly pin the observed pair, then obtain fresh status before any intent. Pinned identity cannot silently change, revision cannot roll back; a different attempt requires restart. Existing explicit `--provider-auth-ipc <dir> <attempt> <account>` remains supported. Local pin/review never replaces terminal challenge or central registry/identity review. No automatic effect or credential input.
- Regression expanded to verify read-only discovery, explicit pin, fresh read and rejection of replacement attempt. No compilation or tests executed.

- Discovery mode additionally supports explicit release only of observed terminal Published/Aborted attempts without a pending intent, followed by discovery/pin/fresh read of another attempt/account in the same window. Remembers up to 64 retired attempt/account pairs in memory and rejects their rebind; sequence stays monotonic. Explicit startup pin cannot be released. Unknown/active attempts cannot be released; host reconciliation or restart is required. This is successive onboarding, not simultaneous provider sessions, account switching for inference or logout.


### Explicit multi-chat draft text checkpoint (Linux)
- With the existing opt-in `--durable-outbox` private directory, both native adapters expose Save all draft texts locally (unencrypted) and Remove disk draft checkpoint. No automatic save. The snapshot contains only the bounded message/title text and acknowledged marker for each exact configured chat, not route, context, tools, selection, undo, credentials, requests or attachment bytes. Owner-private 0600 file, exclusive cooperating-client lock, bounded checksum envelope, file/directory sync and atomic replacement. Directory identity and exact grant set (order-independent) are checked; corruption, incomplete staging, changed grants or coexistence with a pending append fail closed. No auto-replay; restore selects the configured first conversation and restores other text drafts separately. A restored acknowledged revision cannot be saved as a new message without editing it. Before admitting any new append, the entire previous draft checkpoint is invalidated and synced to prevent stale message resurrection; explicitly save again afterward to retain the remaining drafts. Removing the checkpoint does not erase in-memory drafts. Plaintext, no restore-generation binding, no hostile same-UID isolation and no downgrade compatibility guarantee. The normal navigation checkpoint never contains draft text.


### Independent volatile append outboxes (Linux)
Without `--durable-outbox`, every configured conversation can hold one independent in-memory append review, worker/receiver, uncertain result or receipt. Switching moves the whole outbox by exact ID and invalidates the service revision; it does not cancel, poll, retry, confirm or acknowledge the previous request. A parked running worker may finish; select its tab and explicitly poll. The shared native tab caption includes the pending state, and window-close review includes unresolved operations even with empty composers. Normal close confirmation is blocked while any history worker is still marked running; poll it first. Closing after an explicit review can lose unresolved volatile retry state, including the original request ID. Lifecycle administration and pending read still block switching. The durable v1 mode remains single-pending and blocks switching while busy; it is not migrated to per-chat durable journals by this increment. No assistant/provider send or auto-retry.

### Live credential service status and cursor navigation

Both native toolkits share the product credential IPC reader. Providers now offers a distinct Status request (no account inventory implied), refresh of the exact current request, and previous/next account pages. Previous pages are reread through the daemon with validated request cursors; only up to 64 prior cursors are retained, never cached account records. Every read clears the selected account, and cancellation/navigation discards the pending result. The first-page Read action resets cursor history. Account and page navigation have distinct bilingual labels. Status-only replies cannot enable account selection. Registration remains metadata, not proof of native login, account activation, usage or dispatch permission. Linux diagnostic-ipc only; no new mutation or credential exposure. Regression sources added; no build or tests run in this increment.

### Independent durable history outboxes (v2)

The shared GPUI/Floem history controller now recovers and parks one confirmed request per configured chat (up to 16) with the existing explicit `--durable-outbox` flag. Legacy v1 single records are readable; subsequent writes use a bounded checksummed v2 set at the same path under the same exclusive lock. Older readers fail closed on v2 rather than silently ignoring pending requests. Each append persists before IPC dispatch, and acknowledgement removes only the exact matching request, preserving the others via atomic file replacement and fsync. Recovery validates every record and rejects missing grants, duplicate chats, invalid request bodies, directory identity changes, corruption and incomplete staging. The first pending chat in configured order is selected; other recovered requests appear as uncertain in their own tabs. No automatic replay, polling, acknowledgement or permission changes. Switching preserves each outbox and rejects stale actions. The text checkpoint remains globally blocked while any outbox is unresolved; admission invalidates the older checkpoint before writing. Plaintext, same-UID cooperating-client scope, no restored database generation binding, no model invocation. Regression sources added; no builds or tests executed in this increment.

### Exact receipt readback

The shared Chat panel invalidates earlier history when an append attempt starts or reaches an outcome. A concurrent read is cancelled and drained rather than being presented as fresh. A saved receipt enables a separate manual Read back saved message action, reading via the existing history IPC cursor immediately before the committed sequence. It compares exact conversation, sequence, message ID, user role and complete body before displaying a verified readback label. Empty, different or failed replies never prove success. The action does not acknowledge the receipt, remove a journal record or invoke a provider. Acknowledgement waits for any pending read to drain. The next page remains a normal history read; verification is scoped to the one observed page. Source regressions only, not executed.

### Authenticated encryption for durable UI history

Linux history-ipc now accepts `--history-ipc /absolute/private/data a,b --encrypted-outbox /absolute/private/new-journal /absolute/private/keys/history.key` instead of the legacy `--durable-outbox`. Provision the key externally: a random 32-byte binary file, owner-only mode 0600, in an owner-private directory outside both the daemon and journal directories. For example, on a trusted Linux host with new private paths: `umask 077; mkdir -m 700 /absolute/private/keys /absolute/private/new-journal; head -c 32 /dev/urandom > /absolute/private/keys/history.key` (do not overwrite an existing key). Keep a protected key backup separately from the journal; a lost key makes its records unreadable. No key is created, displayed or written by the UI. XChaCha20-Poly1305 uses fresh random nonces and authenticates payload type, exact daemon and journal path/device/inode and UID. The mode marker authenticates the key even when no records remain. Drafts and confirmed append records are sealed before staging; existing atomic writes, checksum validation, limits, explicit confirmations and multi-chat recovery remain. Wrong key, corruption, substituted payload, unsafe permissions or incomplete staging fail closed. Current clients reject plaintext opening of a marked directory. Legacy plaintext v1/v2 readers remain available under the original flag; encrypted mode requires a new journal or an already marked encrypted journal, no automatic conversion, no downgrade support to older clients, no secure deletion of legacy copies. GPUI/Floem distinguish encrypted and unencrypted checkpoint actions and pending status. This is local at-rest encryption, not a trusted restore-generation anchor, secure keyring integration, memory secrecy or protection against hostile same-UID code. Regression sources added, not run; UI lockfile regeneration and platform validation remain separate.

The shared native model regression additionally exercises encrypted checkpoint controls, reordered grants, exact independent message/title restoration, removal without erasing RAM, wrong-key rejection, refusal of legacy mode and grant mismatch. The authenticated mode marker is checked on every journal payload read, including writes that first read the current state; losing or corrupting it during the session blocks further journal operations. No native launch or test execution performed.

### Daemon conversation grant discovery

History v1 gains a bounded read-only ListGrants operation (no target, body, cursor, or admin fields) on the existing authenticated local-owner socket. Single and combined hosts return only their explicitly configured IDs after local owner verification; they do not enumerate arbitrary database conversations or imply live status. Replies reject duplicates, invalid IDs, mixed payloads and unrelated fields. CLI: `ai-daemon lab-history-grants /absolute/private/data`. Both native adapters can start with `--history-ipc /absolute/private/data --discover` (optionally followed by the existing durable/encrypted outbox group), replacing manual ID transcription with an explicit bounded daemon read. A failed discovery blocks startup; recovered requests and draft checkpoints still validate the configured grant set. The Chat control shows observed grants versus current local tabs without mutating drafts, pending requests or authorization; restart explicitly to adopt changed grants. Every later operation still checks server grants and live state. No wildcard, owner-wide catalog, application authentication, or automatic reconfiguration while the UI is open. Linux only; regression sources written, not executed.

Grant discovery also returns optional, exact ordered per-grant metadata from F01 (live/absent/deleted, title and last sequence only for live conversations). The server completes the bounded list under its existing lease before returning; failures return no partial list. Older ID-only replies are displayed as unobserved, never live. Malformed or mismatched metadata is rejected by the wire validator. Chat and CLI display escaped titles and distinguish observed state from the configured grant; no conversation body or admin authority is exposed. Source regression coverage updated; no build or test run.

### Native saved-response transcript navigation

Both toolkits now offer first/previous/next/current refresh and explicit query after the last observed saved message. Cursor history retains at most 64 earlier cursors; oldest is dropped when full, and the first-page action resets it. Every movement reads fresh history through the exact configured daemon chat; failure clears observation, and selection, receipt verification and message detail reset on new pages. The bounded detail viewer exposes every Unicode scalar of a selected message (user or assistant), escaped as text, 128 scalars per segment and 32 per row, rather than truncating at the 256-byte summary. Detail navigation is local to the validated page and revision-fenced. Query after last is offered at the observed end only; empty results can be refreshed manually. No provider dispatch, live streaming, auto polling, or fixture substitution. Corrected stale durable-v1 navigation help. Regression sources added, not run.

### Live Chat source isolation

When history IPC is configured, entering Chat no longer loads or displays `messages.jsonl` or its synthetic search/copy/index controls, even if the fixture exists. The live composer has its own generation/revision token and no dependency on the fixture index. Generic Refresh routes to the current daemon history page, or the first page when no history observation exists; pending reads remain fenced. The saved-history projection remains in the shared service view. No fabricated messages on daemon failure, no background startup query or model execution. The original fixture-only mode is unchanged. Regression sources cover missing fixture, stale composer tokens and no fixture copy; not executed.

### Native primary transcript projection

The accepted history page now supplies primary GPUI/Floem message cards without a fixture index. Bounded Markdown rendering uses the existing non-executable parser. Large or unsupported-control messages use a bounded source-only preview (full escaped detail remains available in service controls); the original body remains in the validated reply and original-copy returns it exactly. Native row indices are page-local, not database sequence numbers; exact sequence/ID remain in the history observation. A separate transcript token uses the service revision, not the fixture search token. Copy and code copy reject stale pages, cancelled reads, navigation and chat switches. Fixture search/selection/reuse remain disabled for live messages. Added source regressions for projection and original copy, not executed.

Primary native card headers now show the exact daemon sequence (including gaps), separately from the page-local UI index; token correlation also covers this metadata. Generic Previous/Next controls route to the same validated daemon cursors in live Chat, never fixture paging. Other panels and fixture mode retain their prior navigation. Source regressions for sparse sequence presentation added; no native launch, tests or build.

### Native live message selection and reuse

Live transcript cards use the existing page-local selection and revision-gated review controls (select individual/all visible messages, clear, copy selected as JSONL, edit a user message into the composer, quote selected). The selection is fenced by the transcript token and reset when its daemon observation changes or disappears. Live JSONL uses canonical conversation ID, actual message ID/sequence, role, timestamp and exact original text from the verified reply, not the bounded display preview. Reuse obtains the original text through the same token; quotation uses daemon sequence labels and existing draft-size/control-character checks and explicit confirmation/undo. No historic mutation, implicit save or provider dispatch; fixture behavior retained. Added regression source for exact export of a long message, not executed.

### Live page-local search and role filtering

Both toolkits expose search for the accepted native transcript page, explicitly labelled current-page search. Existing user/assistant filters, match navigation, focus and clearing use the transcript token, not the fixture index. The bounded scan checks exact original message bodies (including portions beyond previews); it does not load other conversations or send extra IPC requests. Refresh, write attempts, cancellation and switching invalidate matches and their action tokens. Full-conversation search across pages remains a separate daemon feature. Source regressions for original-content and role filtering added, not executed.

### Bounded daemon conversation search

History v1 SearchPage is an explicit read-only operation with literal UTF-8 query (at most 256 bytes), exact optional user/assistant role and keyset cursor. It uses existing owner/chat grant and live-state checks in both host modes. A call scans at most fifteen original messages plus one lookahead, returns at most four matches, and advances to the last examined sequence when more remains (including empty matching windows). There is no unrestricted owner search, body logging, provider invocation, write, FTS migration or unbounded server loop. The wire validator rejects wrong role/content and non-advancing cursors. CLI: `printf %s needle | ai-daemon lab-history-search <dir> <chat> 0 assistant`; use returned next cursor until absent. Source regressions cover empty scan windows and isolation, not executed.

### Native full-conversation search navigation

Both adapters can launch an explicit conversation search from the existing query input and role filter after reading a valid live page. Enter still searches the current page; the separate conversation-search action starts a bounded daemon search. First exits search; previous/next/refresh retain the literal query and role, including empty windows with continuation. Results reuse the verified native transcript, exact copy/export and local draft reuse. Select a result with the message-detail control, then Open selected match: reads normal history from sequence minus one and requires the first full entry to equal the selected result; no fallback or inferred match. No cross-chat or global search, automatic unbounded loop, snapshot isolation across requests, provider execution or new write authority. Tests authored, not run.

### Explicit live conversation catalog adoption

After discovery, the native client can explicitly adopt the observed ordered grant list without restarting. The active conversation is retained by canonical ID, existing retained draft/outbox objects are preserved, and new tabs start empty. A removed tab with any draft, acknowledged revision, pending outbox or receipt blocks adoption. Active removal is blocked; select another retained tab and rediscover first. Durable pending records must fit the new list; an existing checkpoint must match the new set exactly (reordering is allowed). To change that set, explicitly clear the checkpoint after restoring it in memory, apply the catalog, and create a fresh checkpoint. No implicit durable rewrite. Startup still requires the new explicit list or --discover. Adoption is revision-fenced and not a grant of backend authority; each request rechecks daemon permission. Tests authored, not run.

Catalog observation metadata is retained separately from the transient service result to label the native tabs after adoption and navigation. Labels include canonical IDs and explicitly last-observed title/state, never current authorization. New discovery clears the prior observation, and lifecycle mutations invalidate it. Revoked tabs retained to protect drafts are marked as outside the last grant list. Catalog confirmation cannot silently cancel active IME composition. Added shared-model source regression for blocked removal, addition/reorder, stale actions, retained drafts and empty-tab removal; not executed.

### Codex runtime integration from PR #32

Reconciled the exact provider-runtime wire contract and Codex native view from #32 `e77725a73b352dcf2b2d93f3bdc36846241b34cc`, preserving #31 history and catalog changes. Existing authenticated Linux socket client with bounded status, quota/token pages and progressive response chunks, explicit account/session/run targets and optional canonical conversation mapping; generation-fenced GPUI/Floem worker/timer loops, independent review intents for quota/interrupt/compaction/send/attachments/withdraw. Runtime and credential/auth/offline modes remain mutually exclusive. Send proposal is restricted in this branch to the still-unacknowledged committed local history receipt and exact mapped target; no reusing acknowledged receipts, direct raw prompt dispatch, automatic proposal replay or GUI-created attachment batch. Owner-side executable/orchestrator and provider review remain dependencies of #30/#32; actual login, provider execution, streamed display in Chat and Windows are not claimed. No compile or tests executed.

### Claude runtime observation from PR #32

Reconciled the exact Claude runtime/catalog wire contract and native view from #32 `e77725a73b352dcf2b2d93f3bdc36846241b34cc`. Authenticated Linux status/observation and account catalog client, explicit configured target selection and pagination, open a matching configured host only, generation-fenced GPUI/Floem workers and stop/withdraw intents subject to independent review. Both Codex and Claude panels coexist with distinct timers and stale-result invalidation. No automatic account rotation or privilege escalation, no managed Claude send/login or invented usage. Host availability remains required; no tests/build executed.

Live runtime mode now exclusively projects real provider observation lines and controls; no synthetic provider example or stale offline service review is shown even on connection failure. Restored Providers panels start both configured workers on window initialization; navigating away fences their requests. Both runtime flags can coexist in startup order: `... --claude-runtime DIR SESSION ACCOUNT --codex-runtime DIR SESSION RUN ACCOUNT EPOCH` (mapped Codex tuple uses `--codex-chat-runtimes` plus CHAT). Runtime options are explicit local configurations, not discovery or login. Source regression covers both configured workers, no fixture controls and navigation, not executed.

### Conversation-scoped Codex runtime in Chat

Both native candidates expose the existing Codex runtime observation and reviewed intent controls alongside real history when the explicitly selected `--codex-chat-runtimes` target matches both the current history daemon directory and exact conversation ID. Account/run selection remains in Providers; Chat never switches target automatically. Unmapped conversations, different directories and fixture chat do not expose runtime content. Switching tabs or crossing panels invalidates the worker generation and timer; late observations cannot populate another chat. The saved-message receipt, separate host review and no automatic replay remain required. Observed responses are labeled separately from persisted history; this does not append assistant text, grant authority, establish a host, or implement streaming. Claude remains in Providers until its contract exposes an exact conversation mapping. Regression source added; no compilation or test execution.

### Claude session observation in Chat

Opt-in `--claude-chat-runtimes DIR SESSION ACCOUNT HISTORY_DIR CHAT [...]` (before the final Codex arguments if both are configured) adds an explicit local presentation mapping. Both directories must be absolute, and the conversation ID must be valid. The selected Claude session is shown in Chat only when the configured history directory and exact conversation match. Chat reads runtime status/usage/context without querying or displaying the account catalog or other configured targets; only existing revision-checked stop/withdraw proposals are exposed, with independent host confirmation. Account selection remains in Providers. Switching chat or crossing panels fences observations and timers. This is not a canonical server-verified conversation binding: Claude IPC v1 still authenticates session/account at epoch 1, not a chat identity, and does not expose response text, message sending, or streaming. No account authorization is granted by the mapping. Legacy runtime arguments remain supported. Regression sources added; no compilation/tests executed.

### Concurrent account inventory and configured provider targets

The existing `--product-credentials-dir DIR` may precede the Claude and Codex runtime arguments. Providers keeps the paginated, explicitly refreshed inventory and independent runtime workers visible together. The Ready metadata state from #32 (wire value 4) is accepted; legacy Suspended/Recovery hosts still permit inspection but not inventory-to-runtime navigation. A selected unrevoked subscription row can open an already configured, unique target only when the instance directory, account and epoch match (Claude IPC v1 supports epoch 1). The selection revision is retired after successful navigation; the runtime makes a fresh authenticated observation. No login, launch, account activation, transfer, credential material or dispatch authority is inferred. The older standalone credential host in this branch does not emit Ready; #32's retained product host must supply it. The authentication-intent endpoint remains exclusive. Regression sources and checksums updated; no build or tests run.

### Authentication review and published inventory correlation

`--provider-auth-dir DIR --product-credentials-dir DIR` (or pinned `--provider-auth-ipc DIR ATTEMPT ACCOUNT` followed by inventory) enables both existing authentication-intent and read-only inventory controls in Providers. Runtime observation remains mutually exclusive with onboarding, and offline database leases remain excluded. An observed pinned Published account is compared only to the independently read current inventory page, using the same configured directory, account ID, exact epoch, Codex subscription and nonrevoked record. Missing page evidence is not absence of the account; different endpoints cannot correlate. A match does not establish physical login or grant launch. No automatic refresh, approval, login, account switch or replay occurs. Unfinished auth review, host state, uncertain exchange or a running request is included in window close review even outside Providers. An in-flight exchange blocks confirmation until its result is polled; a deliberate close of other unresolved states does not cancel the host. Regression source, bilingual text and checksums updated; no compilation/test execution.

### Current and exact credential inventory queries

Reconciled the shared credential wire contract from #30 `86a93d4`: `CurrentAccounts=3` and `Account=4`, retaining `Accounts=2`. Providers can explicitly query latest epochs (including revoked records), inspect an exact selected account and return to the original page using fresh cursors, or look up a pinned published Codex account with exact ID and epoch at the same configured endpoint. Current pages advance by ID only; historical pages by ID and epoch. Exact responses cannot contain another account or epoch. Empty exact results are distinguished from an incomplete inventory page. Neither registration nor Ready proves native login or grants execution. Legacy standalone hosts in #31 reject unsupported operations; these new queries require the producer from #30, and there is no silent fallback to another mode. Tests added as source only; no compilation or test execution.

### Codex response following and exact reviewed operations

Native Chat/Providers now follow the latest response item in each fresh authenticated snapshot by default; browsing earlier indices pauses following and an explicit Latest control resumes it. A discovered successor resets the cursor without carrying a prior intent. This remains polling of bounded snapshots, not native delta streaming or durable publication. Terminal outcome is displayed separately from the history receipt. Compact/withdraw are pinned to the exact host-offered maintenance run; saved-text withdrawal is pinned to the pending message ID and sequence; both are rechecked against fresh Status before proposing. Attachment offers display the missing exact saved receipt condition and disallow ordinary text fallback. Independent host review, account/run identity and expiry fences remain mandatory. No file picker/ACL, launcher, native execution or new persistence added; regression source written, no build/tests run.

### Claude canonical conversation fence (PR32 5f902740)

Reconciled the existing Claude runtime-v1 wire from #32. Explicitly mapped targets use the conversation fence on Status and require the daemon-reported exact canonical conversation on all status, observation and stop/withdraw replies, including the completion projection and alternate worker path. The local history directory and selected conversation still gate Chat visibility; the daemon must independently confirm the conversation before showing usage or enabling stop controls. Catalog remains excluded from Chat. Legacy unmapped Providers targets retain read compatibility; mapped targets fail closed on missing or different conversation. This imports the client contract, not the registered runtime/launcher implementation from #32. No native response text, persistence, login or execution added. Regression sources and checksums updated; no build/tests run.

### Saved history after an append receipt and credential source registration

The existing daemon history worker now exposes a read-only action to inspect saved messages following a still-unacknowledged committed append receipt. It first verifies the exact conversation, sequence, ID, role and original body via the existing receipt readback, then reads the same conversation after that sequence. Back/refresh use fresh cursors; no provider output is copied or published, and later messages are not attributed to a particular run. A missing/mismatched receipt fails closed; switching scope retires the normal history worker. Also register live credential inventory as an independent Providers source and retain its historical read control alongside authentication, rather than requiring another service source to enable controls. Regression source, bilingual text and checksums updated; no build/tests run.

### Explicit Chat navigation to configured runtime destinations

Chat now exposes an explicit open-target control only when exactly one configured destination matches the current local history directory and conversation and is not already selected. GPUI and Floem use the same action and worker; runtime generation and chat generation are checked on dispatch. Codex allows repeated instance directories only for distinct explicitly mapped sessions and conversations; duplicate or unmapped shared routes remain rejected. This is a view selection, not account activation, process startup, context transfer or authority. A host that does not currently serve the selected session fails closed. Claude retains daemon conversation verification. No automatic account switching or sending. Regression sources, labels and checksums updated; no build or tests run. Local attachment import remains an internal #30 owner API without a picker IPC; no independent file reader or export authority is introduced.

### Provider operation close review

Window close now includes Codex and Claude queued/in-flight intentions, last observed pending host reviews per configured target, and sticky uncertainty. The record is independent of volatile read snapshots, so refresh, tab selection and leaving Providers cannot silently erase it; only a non-regressing observation of the same target/run or conversation clears its pending record. A changed scope retires the record as uncertain. Active exchanges in the current view block close confirmation; retired exchanges are marked uncertain. Host reviews and uncertain effects require explicit close review, never automatic withdrawal, process stop or replay. Successful later Claude stop exchanges no longer clear previous uncertainty. Read-only polling does not by itself block closing. Both native adapters reuse existing window close review. Regression source, bilingual text and checksums updated; no build/tests run.

### Authentication receipt delivery and fresh intent preflight

The existing Codex authentication client reserves two monotonic sequences for a confirmed proposal/withdrawal: fresh Status with exact pinned attempt, account, reviewed revision and allowed/pending step, then the original intent with the next sequence. Changed or unavailable status fails closed before mutation; the host remains the only independent execution authority. Both native adapters now collect the already-running authentication exchange's receipt automatically with a one-shot, sequence-fenced UI wake (manual Poll remains available). The wake performs no IPC, no login polling, no retry and stops when the receiver finishes, including while another panel is selected. Accepted completion advances the existing service revision. The new Claude native auth APIs in #32 remain owner/CLI-only, and are not emulated. Regression source, documentation and checksums updated; no build/tests run.

### Automatic service read delivery

The existing shared service review worker (history, credential inventory, context, agent status, schedules, model catalog, marketplace, downloads, browser and other read sources) is now drained automatically by GPUI and Floem after explicit read actions. One outstanding 150 ms receipt timer per window, with a unique ticket on each arm, collects only the existing receiver; it never repeats the service request or approves changes. Empty observations leave the review revision unchanged; completed/cancelled reads retire the timer, advance revision, discard stale panel results through the existing cancellation fence, and publish errors via existing notifications. Manual poll remains supported. Chat transcript selection is invalidated on a changed token without cancelling composition. This does not auto-submit messages, log in or launch providers. Native Claude diagnosis remains owner/CLI-only. Regression source, documentation and checksums updated; no build or tests run.

### Published native Claude diagnostic (#32 4c47817)

Reconcile inventory wire operation 5 and optional redacted diagnostic field, preserving exact Account=4 and historical/current pagination. The Linux client is adopted without a new launcher. Configure explicitly with `--product-credentials-dir DIR --claude-diagnostic-profile PROFILE` before optional runtime arguments; profile ID is not inferred from a registered account or path. The Providers control reads the already-published diagnostic using the same read worker. Validates suspended state, profile, closed categories and TTL anchored before exchange. Display only reported login, plan and presence flags; never identity/credential material, proof of entitlement, activation or dispatch. A single expiry wake clears the sample without another request; errors fail closed, legacy producers lack this operation. #30 must reconcile producer `diagnose-serve` from #32. Regression sources, bilingual labels and checksums updated; no build/tests run.

### Reconciled diagnostic selection and retained inventory (#32 4e37c21)

#30 `bab0391` now provides the previously missing diagnose-serve producer. #31 reconciles #32's row-selection consumer without replacing the existing explicit native-profile path: when no explicit profile was configured, a selected suspended, nonrevoked Claude subscription record supplies a local profile-ID match (not proof of account epoch). Explicit configured profile takes precedence and is visibly labelled. A diagnostic receipt is stored separately from account pages and their selection, including on failure or disconnected worker. New inventory requests, selection changes, cancellation and panel navigation retire the observation. Same worker/ticket expiry, strict target check and no authority/activation inferred. No build/tests run; regression sources and checksums updated.

### Automatic durable-write and lifecycle receipt delivery

The existing native service receipt timer now also drains active and parked history outbox receivers, conversation administration and scoped preferences after explicitly initiated work, including outside Chat/Settings. It does not submit, retry, acknowledge, apply appearance, delete or cancel any request. Only active history completion invalidates the active history result and cancels an older Chat read; parked completion updates its own tab label without clearing another chat or panel. Administration completion invalidates the cached chat catalog; uncertainty and manual reconciliation are preserved. Empty wakes do not advance revision; actual receipts advance it once per wake. A new exchange retires any long diagnostic-expiry timer so receipts are collected promptly. Existing GPUI/Floem timers reuse the same shared scheduler. Regression source, documentation and checksums updated; no build/tests run.

### Native Claude profile catalogue (PR30 5aaca1e, PR32 921a17f)

Providers now reads the separate native profile catalogue on the existing authenticated credential inventory IPC (operation 6, reply field 7). Pages have independent forward/back/refresh cursors, up to 64 prior pages, and selection is local only. An explicitly selected native profile with private path checks passed enables the existing published diagnostic read; no fallback to another configured account or profile while the catalogue is displayed. The diagnostic remains separate, expires automatically and preserves the catalogue on failure. Ordinary account pages reject catalogue replies. Empty and unavailable are different, metadata exposes no paths or secrets, and the feature never creates, logs in, registers or launches a profile. Shared service worker, automatic receipt delivery, cancellation and revision fences in GPUI/Floem are reused. Upstream wire validation and additional regression source retained; no build or tests run.

### Reviewed external native Claude terminal (PR32 145bad8; PR30 3babd80)

Adopt the existing Linux xterm adapter from PR32, not a second CLI or launcher. Explicit final `--claude-native-terminal XTERM XTERM_SHA DAEMON DAEMON_SHA CLAUDE CLAUDE_SHA WORKSPACE INSTALLATION WITNESS VAULT PROFILE` follows `--product-credentials-dir DIR` (and optional explicit diagnostic profile). Requires exclusive offline product configuration; reject managed runtimes/auth intent and offline database lease. The Providers panel offers prepare and launch as separate steps for native profile creation, official login/logout, open/resume, diagnostic publication, forgetting a never-registered profile, external fence review, suspended inventory, local revocation/reconciliation. Native catalogue selection never falls back to another profile. Local revocation requires the exact suspended canonical Claude subscription epoch 1 row with matching revoked state; the CLI independently revalidates authority and obtains human confirmation. Review expires after 30 seconds; hash/metadata pins rechecked before launch; no shell, injected input, captured output or automatic release. Reuse shared timer for review expiry and terminal exit even after navigation, clear stale Providers data on handoff/completion without disturbing other panels, include outstanding/uncertain terminal in close review and block normal close while handoff active. Exit code is only terminal status, not proof of provider success. X display and xterm required, prior exclusive owner must be stopped manually. This is not a managed chat, atomic physical containment, canonical account registration or Windows support. Regression sources, docs and checksums; no build/tests run.

### Native account-only Claude operations (PR30 d70cd0a; PR24 a574008)

The external terminal adapter accepts `-` for WORKSPACE_OR_DASH in its explicit opt-in startup configuration. Official auth-status/login/logout and published diagnosis now always send the account-only `-` scope, use the native profile's private home through the existing CLI, and do not require a project directory or validate an unrelated workspace. Open/resume require a configured explicit workspace and recheck it before launching. The new official authentication-status review (operation 12) uses the existing `run-serve ... auth-status` path, never a second authentication implementation. UI clearly distinguishes account-only from workspace operations; missing workspace disables open/resume. Existing terminal review/hash/expiry, human confirmation and output separation retained. The daemon must be at the compatible PR30 version; Linux external terminal only. Regressions written, checksums updated, no build/tests run.
