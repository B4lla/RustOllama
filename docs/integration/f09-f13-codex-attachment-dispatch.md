# F09/F13 — reviewed attachment text dispatch
Source: integration/product-f24-f20 at 931e1c106d6a22ace6717e2dc1125fc11e754b31. This change connects the existing F09 export gate to the admitted Codex ActiveRun rather than introducing a second transport.

- Resolve an opaque TextRoute from the actual authenticated, ready thread; bind the account, model, native connection, run, history, policy and compaction mode.
- Compose a single prompt plus one to eight exact UTF-8 derivatives, with explicit untrusted-content separator. The full message is the review preview; the approval fingerprint binds its bytes and route.
- Require the existing F09 lease, explicit Ask approval, verified destination, fresh ACL and exact content. Recheck route before using the existing pinned send_text/send_text_auto paths. Subscription only; no fallback, retries, arbitrary RPC or automatic upload.
- Shared 64 KiB text validation, including JSON-escaping path from the existing transport. Three unit tests written for composition, ordering and total limits. Each attachment requires its own live lease and grant; one failure prevents the sole outgoing turn. Duplicate original/derivative pairs are rejected, and an in-flight RPC blocks route preparation.

Remaining development: wire trusted destination/ACL resolution to the actual F01/F18 authority in daemon, hold authority across physical dispatch, native UI full-preview confirmation and attachment picker, durable receipts, raw image modalities, Claude SDK/terminal separation. The bridge is a library integration, not yet reachable from the graphical composer. No actual provider call was made.

Validation (not run): cargo test -p ai-context-engine --features export-lab --lib; cargo test -p ai-provider-gateway --lib; cargo check -p ai-context-engine --features export-lab. Existing integration lockfile/SHA256SUMS reconciliation remains pending.

## Canonical composer and multimedia preparation

The daemon now prepares an exact persisted user-message receipt using the
canonical selected-message reader. The frozen preview binds the account
epoch, capability, runtime generation, route, prompt, message ID/sequence
and short deadline. Only explicit confirmation of that digest, a fresh
canonical session and exact unchanged message/route can reach the existing
pinned text turn; no auto-send on storage and no retry on uncertainty.
Known quota denial blocks; absent quota or context is not treated as zero.
No IPC/UI connection, tokenizer or occupied-context inference is introduced.

The image-lab/export-lab combination adds a metadata-free PNG candidate
from an authorized decoded image (max edge 512, explicit downscale consent,
128 KiB). The ordered preview supports up to four images and 128 KiB
total, with exact source/derivative bytes, original lease, prompt, model
and destination binding. It requires verified image capability and native
subscription routing. A changed image, grant, route or expired review
invalidates it. The exact pinned upstream image input schema was not
retrievable; therefore the preview explicitly reports transport unavailable
and cannot issue an upload/turn or grant. A future adapter must verify the
wire schema and acquire separate network approval. No raw image, path,
base64 placeholder or silent OCR conversion is sent.

Both text routes now pass the exact content-review expiry into the
existing staged write, not just a relative timeout. That deadline can
only narrow the lease or auto-compaction window and is checked before
staging, before the physical write and on completion. Regression tests
cover exact digest confirmation and expiry, explicit image downscaling,
encoded byte limits, format, digest, revocation and revision changes.
They were written, not executed.

## Canonical saved message and attachment service

The optional codex-attachment-service combines the exact canonical
F01 saved user message with the existing ordered F09 text export plan.
The host supplies already prepared derivatives, live leases, destination
and ACL review. The one-use confirmation binds the saved message receipt,
physical route, full composed plaintext, exact destination, ordered
source/derivative identities and provenance. The daemon re-reads the
message and live binding, obtains every F09 approval, rechecks all current
derivatives and passes the earliest deadline through the pinned text
write. No implicit attachment selection, raw path, image/PDF upload or
fallback to sending the prompt alone. This is the service-side bridge;
a UI picker/registry owner and IPC intent for that prepared batch remain
separate. No execution/validation performed.

## Product credential authority and retained maintenance

The product attachment owner checks the same F18 broker before publishing the offer, after preparation, during local approval, after the final IPC observation and before consuming the exact export. Denial seals the runtime; no downgrade or retry. This is a bounded recheck, not hard-real-time revocation during a physical write. The legacy trusted-host adapter remains separate.

Manual compaction now has a product-owned preparation/drive entry point for an already retained Codex worker and a pre-existing canonical maintenance run. The local terminal reviews the exact account/epoch, session, model, prior and maintenance runs, revision, expiration, observed occupancy (including unknown), and immutable plan digest. While approval is pending the owner revalidates the retained route and F18 authority and services withdrawal; rejection never clears a newer proposal. Only the exact one-use intent can reach the existing compact transport and canonical receipt publication. Independent physical reviews and a prepared run are still required; no implicit launch, new chat turn, or automatic post-maintenance resume. No build, tests, provider calls, or manual CI performed.

## Continue the same Codex thread after maintenance

The existing transactional model-run admission now accepts an explicit post-compaction predecessor only if its completed terminal has the immutable maintenance receipt for the same owner/session/run, matching the independently reviewed new checkpoint and runtime generation. The normal successor still requires a real provider turn; no synthetic turn is introduced. Retained reuse accepts a consumed maintenance controller, and cold restore uses the existing protected journal checkpoint and anchor verification. Both reuse the same admission transaction, account/capability fence, no-parallel-run rule, and native resume path. A receipt is not a physical resume grant. The existing physical reviews, explicit confirmation and product authority remain required. Regression source covers wrong checkpoint/generation/thread, normal admission refusal, and duplicate successor. No build, tests or native provider execution performed.

## Deferred maintenance admission from the product owner

A trusted product caller can now stage a fresh local maintenance run ID and correlation on the exact retained worker without writing a run. The existing IPC proposal and withdrawal contract is unchanged. The review digest binds the proposed correlation in addition to the account, epoch, native route, prior run, checkpoint and revision. Only after independent human approval and fresh broker/route checks does the existing F01 successor transaction create the canonical run, including the post-compaction predecessor path when appropriate. The driver uses its actual admission sequence and then the existing compact transport and receipt publication; errors after admission seal the owner for reconciliation. Unadmitted offers can be discarded after withdrawal or expiry only if the physical route is still exact and the proposed run is absent, restoring the retained predecessor without a fabricated cancellation, automatic resume or prompt. Expiry is handled at observation boundaries; loss of physical authority fails closed. Legacy pre-admitted callers remain supported. Regression source checks transaction rollback on expiry. The actual GUI/host invocation of this product API, independent physical reviews and runtime verification remain open. No build, tests, validation, CI manual or provider calls were performed.

## Product retained-owner handoff and maintenance discovery

The existing ProductCredentials owner now exposes the reviewed park operation after canonical terminal publication, fresh owner-generated local maintenance identifiers, and the same maintenance driver with concurrent inventory reads. The existing Discover exchange can locate a live maintenance offer after terminal publication, without conveying any action permission or exposing a consumed plan. Repeated maintenance requires the exact durable compaction receipt and independently reviewed checkpoint/generation. The retained-owner canonical checks are shared by maintenance and the bounded idle composer tick; history and account inventory remain available between reviewed actions without native polling, automatic compact, implicit successor or provider prompt. Successor handoff rechecks the same broker before and after the physical transition, and product operations require the exact retained instance. Inventory failures are reported separately on successful observations. Regression source covers discovery eligibility; not compiled or executed. The actual executable orchestration and GUI invocation in #30/#31, physical checkpoint/identity authority, Windows and managed Claude remain open. No new IPC protocol or provider supervisor was introduced.

## Canonical Claude conversation correlation for contextual Chat

The existing registered Claude service exposes its immutable F01 scope's local conversation ID. The runtime-v1 protobuf exchange adds optional string fields (request tag 8, reply tag 19) rather than a new socket or command surface. The registered owner supplies the reply identity; the queue rejects a mismatched nonempty request before changing any revision or stop intent. Existing Providers clients may use an empty request and legacy producers may omit the reply field, but strict contextual clients must supply and verify the exact conversation and reject missing claims. The shared UI projection now provides presentation_for_chat(directory, conversation) and correlates observation and stop/withdraw exchanges against the current conversation and previous reviewed snapshot. No new grant, native thread ID, provider response text, or automatic login is inferred. PR #31 must use the strict projection in contextual Chat and reconcile struct literals on recompilation. Epoch 1 remains the current registered Claude limit. Regression source covers missing/wrong conversation, cross-chat stop rejection without mutation, and exact directory/chat projection. Actual managed launcher, native observation production, provider response persistence, and Windows integration remain open; no compilation, tests or provider calls performed.

## Managed Claude reviewed observation feed

ProductClaude can issue one in-process ReviewPublisher/ReviewFeed pair before its existing foreground supervisor runs. The reviewer sees the registered session, local conversation, account, release and latest owner-observed attempt, not credentials. The one-slot handoff accepts bounded typed, independently reviewed data only, checks the pin and current attempt, rejects non-increasing observation time and immediate evidence reuse, and consumes each staged batch once. No new socket, terminal scraping, login inference or provider command. The registered service releases the shared broker mutex while calling the observer and rechecks the same broker and attempt within the original authority budget before publication. Expired, withdrawn, mismatched-attempt or disconnected observations retire old telemetry; withdrawal during a stop review retires the prior challenge. Disconnect invalidates once so a later explicit native stop remains possible. Missing usage/context stays unknown. The existing Linux runtime client exposes a strict conversation constructor/selection, and lab-claude runtime diagnostics accept an optional final --conversation CHAT fence; all second requests retain the exact conversation claim. Regression source covers the feed's monotonicity, single consumption, attempt change, withdrawal and disconnect. Independent production of real native review evidence, actual launcher, response text/persistence, multi-account activation, #31 adoption and Windows still require development. No build, test execution, validators or provider calls.

## Managed Claude owner release, account switch and local revocation

The existing ProductClaude owner exposes explicit stop_owned and revoke_owned_account; both pair local UI revocation with existing F01/F18/native shutdown and drain, preserving independent cause, cleanup, broker maintenance, emergency suspension and UI revocation errors. Close retires UI admission even before supervision and never releases a live worker. After confirmed clean quiescence and successful underlying close, release_for_switch yields a non-cloneable ReleasedClaude bound to the exact shared instance and broker, previous account, conversation and session. open_next_claude consumes it for a different registered epoch-1 account and local session, fresh lifetime revision and normal independent native selection; no automatic continuation, history transfer or login. Any uncertain shutdown blocks that handoff, even after a later drain; explicit reconciliation remains necessary. The shared product owner now invokes the existing idle-account revocation with the same native catalog journal lease, exact registered account, bounded local confirmation and existing broker. A partial durable failure fences the broker and is returned separately; local revocation is not official provider logout. A regression for clean release eligibility was written, not executed. PR #31 643da41 has adopted the strict canonical chat projection from #32. Actual managed launcher, native observation producer, integration of these new account operations in product/UI, responses/persistence, Windows and epochs beyond 1 remain open. No Codex changes, other branch writes, build, tests or native execution.

## Official Claude native authentication and shared registration

Reuse the existing Linux offline external foreground launcher and durable external-run fence. Its fixed mode grammar accepts auth-status, auth-login and auth-logout in addition to open/resume. These map only to `claude auth status --text`, `claude auth login`, and `claude auth logout`; no supplied flags, tokens, shell, captured output or automatic retry. Preview and run require the existing profile, canonical executable/workspace, reviewed hash, private paths, foreground TTY and explicit confirmation. Status exit code 1 is a completed signed-out diagnostic, not trusted identity. Every external invocation retains the fence until independent operator review/release, even on failure. Native logout does not itself revoke local F01/F18 authorization. This path is explicitly unmanaged, not a contained managed launcher, and does not prove process-tree release or credential isolation. `SharedProductCredentials::register_idle_claude` opens the same instance's native catalog lease, selects an independently verified account/scope and calls the existing canonical registration with the shared broker after human confirmation. The broker mutex is not held during the prompt. Any uncertain durable registration now returns ReconciliationRequired; shared registration suspends the broker in that case, preserving separate errors. No automatic registration from CLI success. Official references checked 2026-12-15: https://code.claude.com/docs/en/cli-reference and https://code.claude.com/docs/en/legal-and-compliance . Authentication remains in the unmodified official binary; third-party subscription request routing and credential custody are not introduced. Two regression sources written, not executed. Managed atomic launcher, independent native identity/entitlement authority, observation production, GUI account operation invocation, response persistence and Windows reconciliation remain pending.

## Product-owned native foreground CLI and external reconciliation

The existing Linux external Claude launcher now has a common PreparedRun/ForegroundRun owner retaining the exact Catalog journal lease from preview through direct child wait. Both offline lab CLI and SharedProductCredentials use that owner; no second process launcher, database or credential broker. Native command arguments, TTY, reviewed executable hash, private profile paths and durable external fence remain mandatory. Spawn/wait errors do not clear the fence; cancellation is not a release proof. The shared product can list native profile metadata, run the official foreground CLI, maintain the existing broker and optionally serve its read-only inventory while waiting, review the retained external fence and explicitly release after independent human process-absence review. No broker mutex held over child lifetime. Retained managed owners and account handoffs exclude external operations. Direct exit status remains separate from broker/maintenance faults and from verified login, registration, billing or physical process-tree release. The executable product-credentials claude-native entrypoint reuses the existing reviewed startup with the broker suspended and rejects startup recovery/held dispatch; subcommands list, run, review, release. Run accepts open/resume/auth-status/auth-login/auth-logout only, exact account/workspace/executable and SHA256; local challenge required. Release requires the exact token and separate fresh local confirmation. See `ai-daemon product-credentials --help` with both Linux product and Claude native features enabled. Example command shape: `ai-daemon product-credentials claude-native DIR INSTALLATION_HEX WITNESS_COLLECTION VAULT_COLLECTION --reviewed-boundary run ACCOUNT /absolute/claude /absolute/workspace auth-login SHA256`. The native login is still external/unmanaged and no automated credential entry, capture or product dispatch is introduced. No implicit activation, retry or automatic fence release. Tests of prepared lease and CLI grammar written, not executed. Managed atomic launch, native identity and entitlement producer, metrics, response/persistence and UI/Windows bindings remain open. No change to Codex implementation.
