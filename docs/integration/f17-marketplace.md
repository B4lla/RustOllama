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

## Canonical account inventory (PR #13)

Ported the read-only account page from #13 `f2bc582e7afc2163fb359d0f9c9eb884dd8ffa29` to the existing F01 schema and Linux canonical metadata CLI. Exact installation scope, latest account epoch, bounded cursor, activation/seal/clock and expiry classification. The catalog query now rejects pre-reactivation observations and older account epochs. The response exposes no vault locator, token, endpoint or execution grant. No additional database or migration.

`ai-daemon lab-canonical-metadata <data> <global|workspace|project> <id> connector-accounts <installation> <after|-> <limit>`

Written regressions extend the canonical persistence test. Not compiled or run. Next: reconcile #23 canonical remote manifest and installation authority, #13 dispatch backend and F18 admission, then IPC/UI. No physical effects enabled.

## Canonical remote manifests and physical readback (PR #23)

Source `469c2f26a540721ea169352018e5936c03e193cc`: import exact remote manifest codec and plan-derived stage. New curated draft config-v2 and explicit canonical custom draft are separate from legacy drafts; no automatic resealing or rewriting existing installations. The current legacy catalog preparation remains unchanged until the durable installation host is reconciled.

F01 now resolves an exact active connector revision and activation under the owner lease, checks the artifact CAS binding, reads bounded physically verified bytes and rechecks the binding. The daemon decodes the canonical manifest, checks installation/version, and returns redacted metadata only. No raw bytes, endpoint, credentials, install, activation, or network effects through CLI.

`ai-daemon lab-canonical-metadata <data> <global|workspace|project> <id> connector-manifest <installation> <revision> <activation>`

Written tests cover codec and legacy rejection, scope, clock, disable/reactivate. Not built or executed. Next: reconcile durable installation orchestration, approval, physical CAS stage and F18 barrier; no mutation host imported yet.

## F01 remote installation preparation and approved CAS staging

Selectively ported #23 `469c2f26a540721ea169352018e5936c03e193cc` exact installation head and bounded previously activated history. Reuse F01 owner binding, no new schema. The daemon verifies prior/historical manifest bytes and derives the existing journal Plan; consumes two exact reviews before physical CAS staging. Rechecks canonical head and scope, never recreates tombstones or writes during rollback. New artifact staging does not publish an installation; the next operation requires live activation reviews and the F18 credential fence. The read-only CLI `connector-installation <owner> <installation>` exposes head/history only, not physical verification or credentials. Trusted in-process adapter is gated by credential-marketplace; no mutation IPC/CLI. Written regressions, no builds/tests/CI manual. The source #23 atomic activation transaction is deliberately deferred until its mandatory F18 barrier is connected.

Follow-up: bound staging by the journal approval expiry as well as the catalog review and catalog TTL, reconstruct the plan from F01 immediately before consuming both reviews, and require the deterministic manifest reference for writes. Read-only rollback never creates missing references. No new effect surface.

## Atomic F01 lifecycle under a borrowed F18 retirement fence

Reconciled the #23 atomic transaction with the product's exact leased F01/F18 pair. The resident broker must be suspended, anchored, free of dispatch/stop/vault uncertainty and have already revoked all known accounts of the typed provider (including historical broker locator bindings and vault slots). The fence borrows the actual service and checks its revisions; F01 compares every live account generation in the transaction, revokes metadata, appends or reactivates the reviewed revision or retires it, and returns a receipt. A separate linear catalog permit is consumed before commit, then projected using the existing manager; on uncertain publication uninstall the stale local projection and require reconciliation. No automatic revocation of principal-wide credentials, physical deletion, remote logout, broker resume or network. Restricted to Vercel/Neon/Stripe typed endpoints and quiescent custody. Custom/unsupported providers and unresolved effects are denied. Fresh reviews for final commit after staging. No CLI/IPC mutation yet. No build/test execution.

Follow-up: historical locator/active grant regression, F01 unexposed account generation regression and expired permit projection regression. Stage and commit are now both available through the same product owner/lease, prior endpoint must also match the typed registry, and post-commit readback checks the persisted head and absence of live account rows. No automatic replay. Rebuilding the catalog from durable inventory and user-facing control are still pending. No tests run.

## Recovery and explicitly reviewed account retirement

Ported #23 fresh catalog/manager restoration, with all-or-nothing physical readback of current and historical CAS manifests and an exact F01 inventory reread. Missing cards are Unverified, no active account, credential, tool exposure or trust is restored. Historical rollback still requires a fresh reviewed catalog card; legacy/corrupt/mixed unsupported inventory fails closed. ProductCredentials uses the original lease. Added F18 redacted complete account inventory from F01 generations, historical locators, grants and vault slots. Explicit separate Credential review binds the principal-wide accounts/pending IDs, head, generations, broker revisions, scope and deadline. Execute only after suspended/quiescent checks; revoke via existing F18 service, deliver registered stops, recheck exact inventory. Partial failure requires reconciliation, no retry/resume or physical/remote deletion. Account revocation is irreversible for the same broker identity; no automatic re-enrollment. No user-facing IPC or dispatcher wired yet. Regression source written, not executed.

## Dispatcher F01 contract integration (PR #13)

Source `f2bc582e7afc2163fb359d0f9c9eb884dd8ffa29`: imported the existing F01Journal/Backend/Reservation bridge. Integrated reserve with transient canonical arguments, live journal checkpoints before/after transport, durable unknown reporting, exact terminal time and final delivery check into the existing dispatcher rather than replacing it. Legacy laboratory journal defaults retain old behavior; F01 adapter denies old metadata-only entrypoints. Concrete backend, canonical persistence settlement and F18 registered stop authority still need reconciliation before product execution. No new DB or transport, no tests/CI run. Restoration requires a fresh manager epoch.

## F01 atomic MCP reservation and settlement

Ported #13 `f2bc582e7afc2163fb359d0f9c9eb884dd8ffa29` authenticated-host reservation and exact settlement APIs onto the existing `connector_call` module, retaining the offline APIs and schema 0032. Intent, connector binding, approval and dispatch event are inserted atomically; duplicate or unresolved declarations fail closed. Current catalog epoch, activation freshness, schema/args CAS, effective policy and live run/session are checked; terminal and handoff verify exact durable evidence. Unknown is not success and only independent host classification can reconcile. No new database or schema. This persistence bridge alone does not grant F18 authority or enable MCP I/O. Tests included in the imported module are not run.

F13 projection: reused the authenticated ProductCredentials pair, exact run/session/project mapping, F01 identity and F18 current credential selection to construct the existing Projection for typed read tools. It requires the caller's reviewed identity, checks the exact credential reference, clock/expiry and scope before/after, and does not expose a credential to the caller. No F18 MCP grant or physical SDK session is registered yet. Added source regressions for canonical identity and denial of a forged scope even when an offline declaration is valid; no tests executed.

Removed redundant database-only active/terminal entrypoints imported with the F13 source. All normal live/terminal/delivery paths now use the single authoritative policy-rechecking F01 methods; historical Unknown/reconciliation remain separate, never a new grant. No runtime execution or tests.

## F18 typed MCP supervision and dual-journal closure

Opt-in `connector-mcp` feature, not enabled by default. Ported #13 typed read-only operation and original registration/stop signal, stage custody, one-shot SDK route, and terminal settlement onto existing F18 journal; preserved other operation profiles. A dedicated accepted MCP stop source remains armed through the F01 terminal check and vault/authority close; generic completion/release cannot close it. Typed profile restricted to Vercel/Neon/Stripe. No physical SDK producer or OAuth mount enabled by this change; no product grant issuance yet. No tests/builds executed.

Opt-in daemon feature `linux-mcp-supervisor` registers the existing #13 concrete `DaemonBackend` (F01Journal consumer) and F18 settlement helper, using current F01 schema, actual local UID, exact F01 identity and credential reference. After durable reservation it requires real host authority to supply a registered F18 flight, then checks scope/policy/stop on every checkpoint and F01/F18 terminal closure before delivery. No fabricated Authority implementation: real reviewed-account OAuth/SDK mount, physical evidence producer and IPC remain pending. Added sticky-stop and abandoned-source regression source. Normal product features remain unchanged; no tests/builds executed.

## F18 OAuth record and canonical account binding

Opt-in `linux-mcp-oauth`: ported #13 access-only sealed OAuth record, bounded zeroizing one-use staging, Book handoff/retirement and F18 registered OAuth custody. F01 publishes the non-secret metadata and exact account epoch atomically in existing CAS; restore requires fresh reviewed issuer metadata, exact scope/installation/account and physical bytes, followed by live binding reread. The OS vault remains F18; refresh tokens deliberately rejected. No default activation, remote login, SDK mount or test execution.

## Reviewed discovery publication

Ported #13 ReviewedCatalog and Discovery identity independently of transport. Existing stateless and legacy discovery snapshots retain their profile distinction. The physical input schema bytes and reviewed output disclosure policy are bound to one digest; F01 checks the exact account/manifest/credential metadata and publishes catalog, schemas, seal and initial Off exposures in one transaction. ProductCredentials uses the original lease, F18 current credential selection, independent expiring review and live scope. No automatic tool exposure, browser login, network call, or runtime mount. Next: connect the real OAuth account adoption and HTTPS/SSE producer, not a second SDK stack. No builds/tests run.

## Product OAuth adoption

Separate expiring Credential approval for transferring a previously approved access-only login into the actual F18 slot. Checks F01 next account epoch, physically verified typed installed endpoint, exact Book authorization/expiry, no existing F18 account slots, live owner/scope. Original Book epoch retired before vault creation. F18 create, select, F01 atomic publication, physical metadata readback and repeat F18 selection; only then disconnect the original in-memory epoch. Partial writes return Reconcile, no retry or automatic deletion. An orphaned F18 slot after process loss still needs reviewed cleanup; no remote OAuth refresh or login launch. No tests run.

## Existing HTTPS/SSE route for authorized tools/call

Reused #13's private MCP read plan, SDK adapter and fenced host on the existing #30 DNS/TLS/peer-pinned HTTP client. Added an explicit Call profile with bounded response, exact wire revision/session header, separate call/POST/DNS review, no fallback or retry. Reused the same reviewed Discovery object (no duplicate catalog); route consumes the one-use F18 Stage. Existing manager preflight and snapshot schema checks replace the unreconciled manager discovery method from #13. No mount, actual network call or test execution. Only opt-in features.

## Resident OAuth authority and conversation router

Ported #13 conversation router, service, manager CAS/registry projection and LocalOAuthAuthority, without replacing existing manager or dispatcher. Exact selected tool map is reconstructed from F01 including Off rows; F18 record/credential and manifest bytes/typed endpoint are checked on mount. ProductCredentials exposes a synchronous scoped mount callback borrowing the original resident broker (no Arc of a second broker or database). LocalHost remains responsible for authenticated approvals, live physical observations and egress. No automatic startup, IPC, or real invocation; no builds/tests run.

## Reviewed durable tool selection

Kept a single F01 exposure append helper; added product-specific selection CAS requiring exact current sealed catalog, account epoch, pinned credential metadata and physical input schema, effective read policy, existing mode/version and live session. Selection review binds the target, account, schema, catalog and mode; ProductCredentials checks the actual F18 slot. Off, OnDemand and AlwaysExposed remain selection metadata, not execution approvals. Existing mounts re-read exposure versions and require remount. No UI/IPC invocation or network performed; no tests/builds executed.

Selection follow-up: share the existing private digest/file-stamp reader after resolving the exact scoped CAS ref and blob size inside the transaction. No nested acquisition of the single-connection F01 pool. No validation executed.

## Foreground OAuth login and discovery

Connected the existing reviewed metadata fetch, browser PKCE/loopback exchange and stateless tools/list to ProductCredentials: canonical F01 manifest, exact next account epoch, live policy and no F18 slots before network, monotonic host deadline, explicit tool review, access-only adoption, and atomic catalog publication with Off defaults. Corrected built-in canonical manifest admission (config-v2) without treating legacy digests as interchangeable. On errors retire in-memory token and do not replay exchange. Caller must supply authenticated host and private consent/browser UI. Process-loss recovery of an uncertain login before F01 publication remains pending, as do legacy discovery negotiation and refresh tokens. No network or tests executed.

## Login-to-mount and orphan reconciliation

The completed reviewed discovery can now be consumed to prepare the existing RemoteAccount, with current F18 credential selection, exact F01 metadata, catalog digest and tools, a fresh one-use Stage and shared RouteSlot. Actual dispatcher mount still requires the authenticated host implementation. Added #13 principal-wide orphan proof and two separate expiring reviews for revocation then physical removal of never-published connector slots. Historical references/tombstones, non-connector slots, uncertain health and unresolved connector calls block deletion. No remote revoke, automatic republish or re-enrollment. No runtime tests.

## Correlated output evidence
F10 emits an opaque projected receipt with session, fingerprint, evidence identity, outcome and the exact redacted metadata digest/size. F18 retains it alongside the original returned flight and consumes it only with matching terminal audit. No terminal assertion can substitute an unrelated output. Preserve latest monotonic checkpoint for Unknown. Receipt is not independent proof of remote effects or billing. Tests not run.

## Authenticated foreground consent

Separate Linux same-UID socket with bounded protobuf framing, one outstanding challenge, sequence/nonce/fingerprint correlation, exact owner/project/conversation/action and expiring decision. Client can answer only its displayed challenge; no serialized approval or raw OAuth URL. ProductCredentials resolves F01 scope before creating a channel. ConsentHost implements the existing connector_session::Host, mints Policy::approve only after an affirmative exact response, and latches disconnect/timeout; independent live-check and browser handoff remain required. No listener startup or UI integration automatically enabled. Same-UID hostile code outside IPC threat model. Source regressions, no tests executed.

## Foreground consent listener lifetime

ProductCredentials now binds the private consent socket for one explicit, already-enabled F01-scoped operation. A single independent I/O thread owns accept, framing and consent; it rechecks the same leased F01 scope before and after each challenge and closes on idle EOF/unsolicited input, timeout, cancellation or drop. The scoped guard joins the worker and releases the socket. The existing read-only inventory serve path remains suspended and unchanged. login_connector_with_consent calls the existing OAuth orchestration through ConsentHost (60 s total initial approval limit); the browser callback and independent live observer still belong to the authenticated caller. Fixed kernel UID sampling on blocking host threads without new dependencies. No actual login, listener run, compile or test performed.

## Foreground review consumers

Added the concrete human-only terminal consent client `product-credentials connector-consent DIR OWNER WORKSPACE PROJECT CONVERSATION` and common native UI ConsentSession/Prompt for GPUI/Floem. Both require independently selected active F01 scope, exact pending challenge, wall/monotonic expiration and explicit response. Mismatched context closes the client; hidden bidi/control characters are rejected. The terminal uses the existing controlling-TTY nonce challenge. Common UI adapter is ready for renderer event binding; native panels not yet connected, and #31 was left untouched. No network, runtime tests or builds executed.

## F18 execution consent and network consent under one mount

Added a concrete LocalHost adapter using the same scoped consent channel for F18 credential-use approval and existing network-authority approvals. F18 approval digest binds the typed operation plus actual node/certificate, job/fence, deadlines and limits. Recheck actor, execution lease and live observation after consent; exact expiry, no synthetic approval, no independent physical terminal claim. The mounted service still needs a real ExecutionSource and network Authority; adapters do not fabricate observations or evidence. No new broker or listener. No tests/builds executed.

## Recover account metadata and reviewed catalog CAS

The existing F01 restore now yields the exact latest sealed catalog revision alongside physically verified non-secret OAuth metadata. ProductCredentials restores the account from the actual current F18 slot, canonical manifest, independently reviewed issuer metadata and live read/network policy; unresolved calls block restoration. A new reviewed discovery can use the same seal/publish path with that exact revision and fresh incarnation, with all new tool exposures Off. No automatic replay, login or raw bearer read; the physical authorized rediscovery producer still needs connection. No builds/tests executed.

## Existing F01 delegated execution fence

F16 controlled dispatch explicitly permits model-only effects; it is not expanded into MCP authority. For an existing local read-only delegated agent, reuse F01's attempt_on/current_on, live workspace, gate, node epoch, actual registered certificate and held resource lease. Return the durable running event sequence and minimum task/budget/node/lease deadline; check again at F18 admission, live observation, terminal and egress. ProductCredentials wraps the actual ExecutionSource, requiring its job ID/fence to match the existing attempt ID/running sequence, not fabricating an online peer, physical proof or cost. Remote agents and scheduled model-only jobs are deliberately excluded. No new DB or scheduling subsystem. No tests/builds executed.

## Authenticated OAuth metadata recovery

Use the existing DNS/TLS metadata discovery and foreground consent for an existing account, without browser exchange or token access. Exact F01 metadata digest/latest sealed catalog, canonical manifest and live policy plus selected F18 slot are checked before/after discovery. Recovery digest binds the reviewed issuer/client/scopes, account, target and revisions; record restoration must match the physical metadata exactly. Shared canonical manifest loading replaces duplicate reads. LocalOAuthAuthority now also checks the actual authenticated host clock instead of ignoring host failure. The separate authorized tools/list producer using stored credentials remains pending. No builds/tests or real network calls.

## Separate typed rediscovery profile

Introduced the F10 brokered tools/list plan, private one-use DiscoveryStage, bounded existing paginated discovery and opaque parsed-snapshot receipt. The plan binds the restored OAuth record and exact target; each page still uses the established DNS/POST review. F18 has a separate typed Discovery operation binding run/session, exact metadata/catalog head, policy, workspace and credential; generic completion is forbidden just as for typed calls. This is not a callable product vault path yet: dedicated supervisor registration/settlement and canonical F01 publication must be connected before stored-credential rediscovery is enabled. No secret export or generic HTTP fallback. No builds/tests or live requests.

Rediscovery supervisor follow-up: share the typed MCP arming, staged vault-use and retained close helpers across call and discovery, with exact operation matching. Dedicated DiscoveryFlight/DiscoverySettlement run only the tools/list stage, original monotonic stop/cancellation and fresh Host observations; compare the parsed snapshot receipt to independent terminal evidence, retain F18 hold until exact F01 publication readback. The 32-byte digest is the bounded audit output, not raw network content. No product entry point yet, no test/build or live network.

## Product rediscovery over the existing typed F18 operation

Reuses the concurrent discovery Plan/DiscoveryStage, typed F18 grant, supervised tools/list and linear settlement. ProductCredentials now connects recovered record, exact live run/account/manifest, catalog CAS head and effective credential/network/read policy to the reviewed execution; it requires independent live job and physical terminal evidence. A separate publication approval precedes the existing F01 seal; the F18 hold is released only after exact catalog/schema physical readback and Off exposures. No token export, second lease, tools/call reuse, replay or refresh. Stateless snapshot copy retains identity and expiry while the original is held by F18. Current profile requires a live model run, caller-supplied real RediscoverySource and a short discovery/approval window; no native UI mount or actual network run yet. No tests/builds executed.

Rediscovery integration follow-up: retain the concurrently published ProductCredentials/F01 orchestration. Bind all three effective policy digests into the F18 credential-use approval, honor the original supervisor deadline and stop before catalog publication, reselect the exact F18 credential only after closing the held settlement, and deny stale egress without reopening an already settled grant. No tests/builds executed.

## One foreground session for OAuth recovery and tools/list

The existing metadata-recovery phase is shared with recover_and_rediscover_with_consent. It verifies the real run and account before opening a single private socket, retains the original monotonic deadline through metadata and F18 discovery, and obtains all credential/network/publication approvals from the same authenticated peer. ConsentedRediscovery reuses the actual source's node/job observations and checks exact access, live flags, receipt and terminal before closure. It never uses an external source's approval method or fabricates cost/effects/redaction. The physical source still has to be provided by the actual execution supervisor. No tests/builds/network calls.

## Physical HTTPS observation for F18 rediscovery

The existing HTTPS response path now binds the actual validated socket peer, exact reviewed POST fingerprint, correlated page ID, bounded bytes and parsed response digest into an opaque page-chain observation. Only successful checked HTTPS pages can produce a complete chain; declared/test/legacy pages cannot substitute it. The original stateless snapshot and its review copy retain the same chain, and the typed DiscoveryStage requires it. F18 persists the digest of the parsed discovery plus transport chain, instead of snapshot alone. Catalog identity is unchanged. No token/raw response persisted; this is transport evidence, not proof of OS firewall policy, cost, remote cleanup or all effects. No builds/tests/live network calls.
