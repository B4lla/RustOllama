# F01/F13 — local Codex runtime control intents

A separate provider-runtime-v1.sock uses the existing private-directory,
SO_PEERCRED, bounded frame and session deadline helpers. The client must
provide the exact logical session and run even for status. Status exposes
only account/epoch, logical IDs, phase, revision and expiry. It cannot
discover another run, receive a native thread ID or send arbitrary RPCs.

The trusted owner samples the current authenticated ActiveRun and canonical
F01 binding before serving requests. Each sample has at most 15 seconds of
validity. One revision-bound pending intent may request quota refresh or
interrupt of the exact native turn. Changed routes, phases, turn identity,
expiry or allowed actions invalidate the intent. The supervisor consumes
it before any await, independently confirms the human gesture, rechecks
F01 and the pinned owner, then uses the existing typed request. A write
failure requires reconciliation; no automatic replay. The synchronous IPC
dispatch cannot perform native operations. The underlying owner remains
responsible for polling replies and publishing terminal records.

No real launcher binds this socket in the product yet. No UI client,
persistent intent queue, Windows transport, live token/window payload
over IPC, compositor send or manual-compaction IPC has been connected.
The existing UsageView is returned only to the trusted caller. The
deadline bounds admission and the requested timeout, not a hard real-time
revocation fence. Native authority and owner serialization are required.
No compile, tests, CI or provider operations have been executed.

## OAuth composition

The canonical onboarding controller now uses the reviewed external
registrar stage, with a single canonical account publication after
native activation, and a live shared clock for stage freshness.
The intent executor checks F18 before ordinary effects and clips the
requested timeout to the remaining intent lifetime; cleanup may still
be requested after a broker denial. Publication uncertainty is latched
as Reconcile, and the IPC status cannot advertise a published epoch
until the controller reaches Published. The same anchored broker must
be supplied by the owning host; this is not proof of actual OAuth.

## Reviewed response and usage pages
Runtime status includes a content snapshot revision separate from the
control revision, response item count, omitted completed items, quota
window count and native terminal outcome. Only the authenticated live
owner samples it, and response publication requires exact F01 turn
receipt persistence/readback. Each response page contains at most 1024
UTF-8 bytes from one sanitized item, with exact ID, offset, total length
and native item completion. Consumers replace the previous preview,
not append raw deltas. Usage pages expose the existing reported/unknown/
not-applicable counts (including measured zero), thread cumulative and
last-call counters, model context maximum and one quota window per
page; no occupied-context or billed-token estimate is inferred. The
snapshot expires no later than its quota, lease and authorization.
Client helpers reassemble one item or usage view, reject mixed snapshots,
account epochs, duplicate windows, mismatched lengths and invalid
UTF-8 offsets. They do not retry automatically. Existing 4 KiB frame
limit is preserved.

## Saved text intent
SendSavedText proposes only an exact canonical message ID and sequence
in the bound session/run. It is not a request carrying a raw prompt,
attachment, arbitrary path or RPC. After independently approving the
intent, the host prepares a fresh saved-message review and must display
and separately confirm its exact full text and destination. The
confirmation defaults to deny. The intent deadline also bounds the
content review and physical write. Unknown quota is not zero, and known
quota denial or unresolved native effects prevent sending. Attachments
remain a separate explicit reviewed route.

These are server/client building blocks. The actual graphical UI and
physical owner launcher still need wiring. The wire is an unreleased
development contract; existing consumers must be updated together. No
socket, provider request, compilation or test execution was performed.

## Retained maintenance endpoint
An exclusive retained owner can use the same local runtime socket with
the separate maintenance controller (not concurrently with the active
run endpoint). The host prepares a distinct canonical maintenance run
and reviewed checkpoint before exposing a Retained status. Only a
revision-bound Compact intent is accepted; no arbitrary checkpoint,
run creation or authority comes from the client. The pending intent and
one-use plan are consumed before the host's independently confirmed
maintenance call. Revalidate the retained process and canonical session
before serving; expiry or drift invalidates the plan. The existing
manual-compaction path still owns the fresh Gate/Book and native reviews,
result and uncertainty. No terminal record or successful compaction is
fabricated. The launcher and graphical consumer remain to be connected.

## Prepared attachment batch intents
The optional attachment service can expose a separate single-batch
controller on the runtime socket instead of the active text controller.
A host-generated batch ID, exact saved message receipt, number of
derivatives and total outgoing UTF-8 bytes identify the offer. Only
SendAttachments can be proposed or withdrawn for that batch; no raw
path, prompt, source data or approval crosses IPC. The local host
must revalidate the canonical message and live route before serving,
display the complete composed text and destination, and independently
confirm the consumed batch. The attachment service then rechecks all
F09 grants, ACL and leases before the sole pinned write. Failed or
expired approval cannot silently send the saved prompt alone. A real
owner must serialize endpoint transitions and preserve registry custody;
the picker, product launcher, multimedia transfer and graphical client
remain separate. Protocol regressions written, not executed.

## Exclusive runtime hosting

HostedRuntime binds one provider-runtime listener under the existing
instance directory and owns exactly one controller enum: Active,
Maintenance or (opt-in) Attachments. A fresh random revision seed and
monotonic high-water mark fence old control revisions and data snapshots
across mode transitions. Pending intents prevent transitions; dropping
a prepared plan requires explicit discard. Returning to Active requires
a fresh canonical/live run sample for the same session and account.
The principal retains all actual F01, ActiveRun, F09 and process leases.
Only the trusted owner chooses transitions or executes the typed
controller. Short socket exchanges do not perform provider effects.
The top-level launcher and GUI still need to instantiate and drive this
host; it does not itself schedule multiple runs or create native workers.

The imported HostedLogin now retains the exact F18 broker as a mutable
borrow throughout login, and forwards the async external registry
review to the unified OAuth stage. The Claude registered owner checks
the latest account epoch before effects or principal-wide revocation.

## Bounded active product driver and terminal review

HostedRuntime.drive_active composes the already admitted native owner,
one bounded pinned poll, canonical receipt persistence, fresh runtime
snapshot, one short IPC exchange and the existing independently reviewed
intent executor. It skips additional native reads after a terminal
receipt and seals the host after uncertain effects or failed observation
publication. The caller retains actual worker and database leases.
Review_terminal and publish_terminal bind the terminal receipt and
explicit completed-text retention choice; publication consumes the plan,
seals IPC first and uses the atomic canonical terminal/history transaction.
A failed or ambiguous publication keeps the host in reconciliation.
The owner still has to park/release the physical process, resolve
approval/tool state if outstanding, publish maintenance results, and
connect this driver to the actual product entrypoint. No provider request,
test, compilation or CI was run.

## Completed maintenance and retained process cleanup

A hosted runtime now pins the exact worker (including runtime epoch) after
a fresh canonical/native review. After canonical terminal publication,
park_completed seals the IPC cache, calls the existing reviewed physical
park path and re-reads the published retained checkpoint. It may enter
maintenance only after the previous run's canonical terminal. The
maintenance bridge preflights the distinct F01 run, executes the consumed
manual intent on that retained worker, checks the new checkpoint and
publishes the maintenance terminal with the expected Model predecessor
and local guarded clock. It does not create a chat turn or store context
measurements as token receipts. Unknown/failed native effects and
uncertain publication seal the host, with no automatic replay.
A successful maintenance run becomes the new retained run identity.

close_retained uses the existing independently reviewed native release;
only a published journal release is treated as clean closure. stop_owned
is the explicit physical cleanup path for the exact pinned worker when
effects or holds need reconciliation. It requires the existing independent
process-tree/handles/callback exit review, but no current login authority.
Direct exit does not clear a durable hold or prove logout. Closed or
reconciliation-required hosts cannot serve new control effects. Actual
launch, independent OS/registry reviews and GUI composition remain to
be wired and validated.

### Durable manual compaction receipt (schema 45)

The retained host publishes the exact before/after checkpoint digests, optional reported occupancy, outcome, native observation time and successor runtime generation in the same SQLite transaction as the distinct maintenance terminal. Readback is scoped to the local owner and logical session/run. Missing occupancy remains NULL, including when the other measurement is zero. No synthetic chat turn, physical resume grant or reconstructed historical receipt is created. Existing schema-44 completions remain without receipts; upgrade is explicit. Backup inventory and semantic checks include the new immutable table. Failure or expiry rolls back the terminal and receipt together; no native retry is authorized.

## Native runtime command-line clients

On Linux, `codex-provider-service` exposes `lab-codex-runtime` for an already running authenticated owner. It requires the absolute instance directory, logical session/run, exact account ID and epoch. Status, usage and reviewed responses use the real IPC; usage and response reconstruction is bounded by the initial snapshot lifetime. SendSavedText, quota refresh, interrupt and compaction can be proposed or withdrawn only against the exact displayed revision. The send accepts a saved message ID/sequence, not a raw prompt. A successful proposal is not evidence that the provider executed it. The native owner must independently confirm and revalidate the effect. No automatic retry or fallback is added.

The existing Claude client now reads actual reviewed observations and submits/withdraws revision-bound stop intents for the explicitly selected session/account (epoch 1). It does not send arbitrary terminal keys or claim real login. The Codex selection and idle-account paths reject superseded epochs and re-read canonical identity after asynchronous review. A historical source session can still be used for a no-transfer switch; the target must be current and unused. These are clients and admission fences, not a physical launcher or a Windows implementation.

## Native desktop runtime consumer

The shared GPUI/Floem Providers panel can connect to explicitly configured Codex hosts with final `--codex-runtime DIR SESSION RUN ACCOUNT EPOCH` or `--codex-runtimes` followed by up to 16 such tuples. Existing Claude targets can be provided before the final Codex flag. Both panels use the authenticated sockets and isolate their samples by account, epoch, logical session/run and request generation. Each refresh reads one bounded reviewed assistant item and usage pages from a single snapshot, clears old data on navigation/selection/expiry, and schedules read-only refreshes. The panel can propose quota refresh, interrupt and compact or withdraw a pending intent; the exact revision and original TTL are checked again before submission. Claude stop/withdraw now uses the same explicit fresh-status preflight. Unknown or uncertain results do not authorize a retry; subsequent reads do not prove an earlier action. No raw prompt, credential, native terminal input, implicit account transfer or API billing was introduced. The actual physical launchers, GUI chat composer handoff and Windows remain pending.

### Current account catalogue and uncertain UI operations

The product credential inventory now supports a distinct CurrentAccounts operation, backed by the principal-wide newest epoch for each ID regardless of provider. Revoked accounts stay visible, but superseded epochs cannot appear as current candidates. The original Accounts operation remains available for historical reads. The desktop credential inventory uses the current catalogue and an ID-only cursor; the daemon remains suspended/recovery-only and never grants native login from metadata. The CLI exposes current-accounts separately. The desktop runtime views retain an uncertainty notice when an in-flight intent is abandoned by navigation; a late completion cannot attach to another account. Regression sources added, not executed.

## Product credential owner and native host lifetime

The Linux product credential owner now provides a Codex onboarding launch entrypoint using its exact leased F01 instance and F18 broker, with independent terminal confirmation and the existing gated cgroup/native authority. The caller retains the journal, external anchor, physical authority and hosted login. The new foreground loop observes shutdown between bounded cycles; it seals the IPC intent queue and requests bounded physical abort on expiry/error/stop. An activated but unpublished receipt is preserved for recovery; a direct child exit is not profile release. Both the original and cleanup errors are retained. The Linux Claude product owner can transfer the same broker into a shared registered-service owner, open the pinned host on the existing instance (no duplicate exclusive DB open), maintain and suspend that broker, and recover exclusive ownership only after all registered service references have been released. No physical launcher or independent authorization source is manufactured. Claude canonical F01/F18 checks now use the durable system wall clock rather than the native session's relative monotonic clock; native observation and TTL continue to use their existing monotonic clock. Idle revocation rechecks the exact latest account before mutating. These are source changes only; no build, test, native login or provider contact executed.

### Local Claude confirmation and revocation

The product credential owner can now publish a reviewed, selected native Claude subscription profile using the exact retained database and broker after a fresh controlling-terminal challenge. This does not claim to implement official Claude login. The registered runtime has a foreground run_until_terminal driver: while a stop proposal is awaiting the independent human challenge, it continues bounded custody ticks and accepts withdrawal/status IPC. Any revision change, expiry, attempt change or stop signal invalidates the challenge. Approval is single use and bound to the exact intent. Stop and drain remain separate from logout and physical-release proof. Active and idle local revocation now persist the F01 fence first and attempt registered F18 stop delivery even on an ambiguous broker result; unresolved workers remain reconciliation-required. Regression sources added without executing tests.

Shared-to-exclusive broker transfer requires explicit suspension before reclaim, then independent cleanup review before enable; reference count alone is not cleanup evidence. Stop review prioritizes a ready terminal reply over an overdue timer but rechecks native custody before confirmation. F18 stop delivery precedes readback and is also attempted after a timed-out active revocation without replaying the durable write.

## Native Codex composer handoff

With Linux history-ipc and diagnostic-ipc enabled, final `--codex-chat-runtimes DIR SESSION RUN ACCOUNT EPOCH CHAT [...]` explicitly maps each configured Codex endpoint to a history conversation. Save a user message through the normal history outbox; its committed message ID and sequence are retained in memory until a new message is staged or the target is reset. The Providers panel can propose that saved receipt only on an exact directory/conversation mapping and fresh runtime revision; the host independently re-reads the canonical chat and reviews the actual text before any provider send. A host-prepared attachment offer can be proposed only for the same saved receipt and exact offer; withdrawal uses the exact batch. No local raw text/path/attachment grants are added to runtime IPC. Each receipt can be proposed at most once in this UI lifetime (bounded to 256, not durable across restart); failure/withdrawal does not automatically retry or fall back to text. Existing unmapped runtime targets remain read/control only. Actual launch, host-side attachment preparation from UI file selection and Claude native conversation remain outstanding.

### Canonical history on the retained provider owner

The Codex product runtime can bind both provider-runtime and local history sockets from the same F01 instance and F18 product owner, after independent terminal confirmation of the account, epoch, session, run and conversation. The history endpoint only accepts ReadPage/AppendUser for that exact canonical conversation; chat administration and provider execution are not routed through it. Its bounded exchanges run between native polling and the next sample. An ambiguous history append uses the existing exact ID/body retry contract, never a provider retry. The transactional F01 append/bind methods needed by Codex now take a shared Instance reference, so the existing Arc retained by the credential service is usable without reopening the DB or bypassing the lease. Active/retained Codex review rejects superseded epochs; active review also rejects future registration time. This does not start a physical worker; the caller must still supply the admitted ActiveRun and independent authority. No tests or build run.

The explicit Codex CLI now displays a host attachment offer and proposes/withdraws only its exact batch ID. Both CLI and GUI locally cap reviewed attachment/maintenance snapshots to 15 seconds while accepting a bounded host plan lifetime up to 120 seconds. Product runtime binding requires current epoch 1 and a fresh F18 native-account review after local confirmation. No provider effect has been executed by these source changes.

## Explicit unmanaged Claude Code foreground mode (PR #24 reconciliation)

Ported the Linux external foreground path from PR #24 (1cf3d5e5) without replacing the managed registration/selection APIs. A local operator can preview the exact official CLI binary/hash, choose an isolated registered profile and workspace, and start open/resume in the real foreground terminal. Native authentication, /logout, model selection, conversation and /usage remain in Claude Code; no prompt/output capture or API credential import. A durable external-run marker blocks all catalogue/managed selection and staging recovery until separately reviewed release. The direct child exit is not evidence that descendants are gone; release remains an operator assertion. Authentication report projection is redacted and diagnostic, never account authorization. This separate mode is not a fallback for managed AtomicLauncher, nor a GUI or multi-provider host. No provider contacted or command executed.

### Native Codex local confirmation and logout composition

The active owner now separates observe/poll from executing a proposal. A concrete controlling-terminal reviewer shows the exact account/epoch/session/run/revision and, for saved text, the entire escaped outgoing body plus canonical conversation/model/receipt. During the bounded challenge it continues native polling and handles IPC withdrawal. It rejects the exact proposal on refusal/expiry, then re-samples before consuming a one-use confirmation; fresh plan must match full reviewed body and route. Evidence references from bounded intermediate polls are retained. The retained product credential owner can drive this reviewer and perform explicit Codex revoke and dedicated native logout using the existing canonical F01/F18/native fence. This does not construct an ActiveRun, independent logout Host, cgroup or managed launcher; no actual native calls were executed in development.

### First native Codex run admission

The product owner can now select a reviewed subscription account before F01 creates its first model run, then reserve the exact linked model run on the same database/broker. Admission rejects an existing provider binding, another run in the session, a superseded epoch, a stale capability digest or conflicting physical owner. The non-clone reservation prepares the real executable and launches through the reviewed cgroup gate; a retained Starting owner attempts bootstrap once, keeps physical ownership across failure/cancellation, and exposes only a ready handoff or retirement. ActiveRun attachment uses the original pinned authority and negotiation; only an independently installed native-thread mapping is publishable to F01. No launcher authority is synthesized and the executable CLI is not yet a full standalone orchestrator. No validation or provider execution.

The product owner can now create the exact first F01 run (Queued → Preparing → Model) atomically and reserve its worker. Creation verifies live project scope, unused session, current native subscription account, current capability digest and guarded time inside the transaction. It neither claims a native effect nor permits replay; if the subsequent native reservation fails, the existing run requires recovery. A successful terminal publication preserves the same history listener for continued canonical conversation access; failure still seals it. Regression source covers rollback on expiration, wrong capability, duplicate run and post-binding refusal; not executed.

### First native thread acknowledgement

The retained product owner now has an explicit first-thread operation: check the real bootstrapped process and exact F01/F18 scope/account/capability, independently confirm read-only thread/start, submit once, poll the actual pinned acknowledgement with a bounded budget, obtain a host-reviewed native/checkpoint mapping, revalidate and publish the canonical session. The caller retains the ActiveRun and FirstThread state on cancellation/failure (Uncertain before the first native write); no automatic replay or generated checkpoint. Runtime publication also requires the saved provider binding, matching run and current negotiation capability before and after confirmation. The independent physical mapping authority, executable-wide orchestration, next turns, attachment export, Claude managed launcher and Windows remain outstanding. No validation or provider execution.

### Explicit terminal and same-thread successor

The product owner can derive the exact current model event sequence, review native terminal outcome and full escaped retained completed response, and commit its terminal and selected text through the existing canonical transaction. Denial does not write. The original conversation history listener survives successful terminal publication and parking; failure closes it. A new explicit same-account successor can create a guarded F01 model run against the exact saved native session and latest completed chat run, then resume the retained child with independent physical review and publish a fresh runtime revision. It is intentionally limited to the same current capability and completed predecessor (no automatic retry, migration or successor after maintenance/failure). A failed or cancelled transition after the mutation fence remains sealed for recovery. Independent checkpoint/custody authority, executable-wide orchestration and GUI run switching are still required. No runtime tests executed.

Initial native thread publication now checks the exact first unbound model run, live canonical scope, current native account/capability digest and deadline inside one F01 transaction. It refuses duplicate publication and rolls back on expiration. Extended regression source also covers exact completed predecessor, wrong native thread, parallel successor refusal and canonical model event sequence. No tests run.

### Read-only current run discovery

The existing authenticated runtime socket supports Discover for one exact local session with an empty run and no action/revision/payload. Only the pinned, sampled live controller can resolve it; the reply strips all action/pending fields and never contains pages. The mapped desktop target (explicit --codex-chat-runtimes conversation mapping) follows a new run only on a fresh read in the same session/account/epoch, then fetches an exact status and immutable pages. Unmapped targets and every intent remain exact-run. No automatic replay, account rotation, or new process is triggered. Reconfiguration failure clears old targets. Protocol and UI regression source added; no validation executed.

### Native attachment batch owner

The retained product owner prepares the canonical saved-message offer from actual F09 prepared fragments, leases, registry and independently resolved destination, then exclusively drives the attachment controller. The local terminal review shows exact full outgoing text, ordered original/derivative labels and hashes, provenance, route and destination fingerprints; the batch intent and digest are single-use. The driver polls and services withdrawal while the operator reviews, and repeats canonical checks before consumption. The existing F09 policy/ACL/lease checks remain mandatory at native send. A successful request returns to a fresh active controller on the same worker; uncertain send or publication seals the surfaces, with no text-only fallback. This is a text-derivative workflow, not binary upload or file picker implementation; selection/import and effective destination authority still require trusted host composition. No execution/validation.

### Concurrent product inventory and desktop navigation

The retained product credential owner can bind and drive a bounded read-only account inventory on its existing instance, including an explicit Ready metadata state only when the broker is enabled and unheld. The suspended standalone CLI still does not activate authentication. The desktop can display credential inventory alongside existing Codex/Claude runtime controls; a selected unrevoked subscription Codex account can navigate to a unique already configured matching instance/account/epoch runtime, followed by fresh exact status. It neither launches nor transfers a conversation or trusts catalogue metadata as authorization. No execution/validation.

### Cold Codex restart restoration

Compose the existing protected checkpoint restore with canonical successor creation and new gated process admission. The retained product owner checks saved account epoch, current capability, scope, independent anchor, checkpoint, profile and previous completed run; no live competing worker or unresolved effect is accepted. Propagate the original NativeLink through reservation, bootstrap and ActiveRun attachment, never invent a new thread reference. A separate one-shot RestoredThread operation confirms thread/resume, polls the actual acknowledgement and complete paginated history, and requires independent comparison against the saved segment before declaring the operation published. An incomplete/ambiguous native operation remains uncertain and cannot be replayed. A caller still needs to reconstruct the reviewed segment and official checkpoint/history authority, and to bind the runtime after successful resume. No actual provider call or validation executed.

### Product foreground turn supervisor

The product owner now drives an already admitted Codex turn with a retained runtime, broker and optional inventory listener. The same account broker is maintained and checked before observation, during human intent review and immediately before consuming the intent; a stop future is polled only at safe boundaries and latches against any subsequent effect. A terminal with outstanding ACK continues bounded polling; an observed terminal is separately reviewed and published, with no automatic next turn. Shutdown or fault seals both IPC surfaces, attempts broker suspension and exact reviewed physical stop even if suspension fails, and preserves both failures and direct-exit evidence; no claim of durable release. A declined terminal review returns ownership to the caller without retry. Read-only inventory peer failures are reported without killing the provider. This composes the turn loop, not the executable admission/checkpoint authority or full attachment/maintenance/Claude orchestration. No compilation or runtime execution.

### Product Claude foreground ownership

A supervised Claude session is now constructed only from the actual registered shared product owner and its matching revocation handle. The guarded native cycle services F18 maintenance and the same-instance read-only credential inventory before polling, during a stop review, and before applying the stop. It revokes the exact native UI principal before drain, retains separate broker/UI/physical failures, and refuses repeated supervision of the same ended owner. Closing still requires quiescence; a failed close returns the original registered owner and revoker. Normal local stop does not revoke the provider subscription or suspend unrelated accounts. This does not implement AtomicLauncher, NativeUi, provider observations or actual executable activation; no provider invocation or validation executed.
