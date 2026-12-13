# F01/F18/F14 — canonical Claude Code accounts

The existing official human-only CLI catalogue and native selection are
reused. The registration API requires a selected verified official
isolated native login, zero-extra-charge review, exact live project/session,
fresh authority before and after the broker inventory check, and explicit
confirmation. F01 stores an opaque digest of account, observed login binding
and generation, not a credential or fabricated F18 slot. New enrollment
requires a new internal account ID. The profile projection exposes only
registered/revoked/paths-available and unverified authorization.

The existing Linux Service::open_registered entry point opens the same
instance and profile journal, checks the exact canonical logical session,
unused session state, account epoch and registration reference, F18
inventory, and revalidates the existing selection before constructing the
dispatcher and binding the native human IPC endpoint. This does not bind
a fabricated provider thread or start a process. The older Service::open
remains the explicit laboratory route. F18 is checked at entry; the supplied
native authority must independently enforce revocation and login on every
effect. No automatic account rotation, model prompt injection, API billing,
usage inference, terminal transcript extraction or Claude SDK activation.

Concrete official login observation, AtomicLauncher, NativeUi/Painter,
Windows implementation and product UI are still required. The account
catalogue and adapters are not proof that a subscription is authenticated.

## Revocation and pinned native UI route

The native selected generation is rechecked against the current physical
profile, binary, catalogue fingerprint and journal after external async
work. The pinned human UI broker also has a registered-account opening
route. Idle revocation requires the held catalog lease, exact canonical
account and fresh explicit review; F18 is revoked first and F01 second.
An outstanding stop request or partial write requires reconciliation.
The profile and native credential files are preserved. No provider-side
logout or removal is inferred. Native session/turn IDs remain unknown;
there is no fabricated provider_session_binding and no durable mapping
from an interactive CLI attempt to the logical session yet.
Regression tests for registration-reference drift, catalogue change,
clock and revocation review are written, not executed.

## Logical session correlation before spawn

Registered Claude services now configure an exact local session and
controller epoch on the selected journal. The reservation record writes
this correlation before the existing physical launch boundary. V3 payloads
retain the v2 envelope and include the logical session and account epoch;
legacy v2 payloads retain their original canonical encoding. V3 lifecycle
checksums bind the complete reservation, not merely the native review.
Mismatched epoch, scope, account or local session cannot reserve or clear
a different attempt. No additional SQL migration or native thread ID is
introduced. The existing reservation remains until physical release;
this is recovery correlation, not an archived transcript or successful
provider turn. The local filesystem journal is cooperative and the
existing native host remains responsible for actual physical authority.

## Owner lifecycle and recovery

The native controller now exposes a host-only sampled lifecycle projection
without a connected peer or input grant. The daemon associates it with the
selected canonical session and reports idle/review/preparing/suspended/
interactive/stopping/uncertain/recovery-required distinctly. Account
reselection is reported only after shutdown admission and full quiescence.
Startup recovery reads the V3 reservation correlation and checks the
historical account and current canonical project/session separately;
missing/closed/revoked records are diagnostic, never a reason to block
privileged cleanup or adopt the old process. This view does not expose
PIDs, paths, evidence, raw native IDs or credentials. Regression tests
cover legacy encoding, local correlation after restart, epoch mismatches
and lifecycle receipt substitution. No tests/build/CI were executed.

## Continuous registered service guard

The registered entry point now returns a distinct owner that retains the
same shared anchored F18 service for the entire lifetime. Before each
bounded IPC tick and authenticated local terminal gesture it checks live
F01 session/scope, immutable account epoch/registration, broker inventory,
revocation and dispatch hold. A 250 ms budget covers broker lock acquisition
and the asynchronous review, using the existing wire clock plus elapsed
monotonic time. The broker mutex remains held for the bounded synchronous
effect; adapters must not acquire it recursively. A denial closes admission
and requests cleanup, while drain and recovery remain usable without
credentials. The legacy lab route is unchanged. The caller must keep
driving the owner and enforce native deadlines independently; this is
not an autonomous or hard real-time revocation monitor. The concrete
native authority remains mandatory. The Codex launch gate is not used as
a substitute for the atomic Claude launcher.

## Physical parent identity before launch

The Linux platform pins the actual cgroup-v2 domain parent descriptor
before confirmation, checks its boot/device/inode and current pathname
before and after launcher attestation, and creates the fresh child from
the retained descriptor only. It refuses root, non-cgroup and threaded
parents and rechecks after the durable group intent and creation. No
existing group is adopted. This does not prove exclusive delegation or
supply clone/exec suspension, terminal ownership or a native launcher.
Regression tests for invalid parent paths and review-time fencing were
written, not executed.

## Reviewed capability, usage and context metadata

The registered Claude owner can request a read-only observation from an
independently trusted native observer. It rechecks F01/F18 and uses the
exact native login pin and canonical session. The capability policy
exposes native-human-only, unknown, unsupported and policy-blocked
states; it does not authorize SDK, headless automation or compact
commands. Observed account windows remain separate from per-run usage.
Context is accepted only for the current interactive attempt. Missing
counts remain absent; no context maximum, percentage, billed tokens or
cost is inferred. The response expiry is bounded by the earliest
capability expiry and login review. A supplied observer must enforce
its own synchronous effect/time limits; no provider network request,
terminal parsing or actual observer implementation is added.

A selected registered account can also inspect the existing typed
configuration inventory in its exact reviewed workspace. The daemon
projects six source categories, known model/effort aliases, declared
permission modes, model counts, findings and managed-source absence
without paths or arbitrary values. Effective model and effort are
intentionally unknown. Both the native selection and broker are
rechecked; this is a read-only settings projection, not an entitlement
or execution grant. No usage receipt is fabricated in F01: reviewed
native account windows/context do not represent measured run-level
tokens in schema v22. Tests are written but not executed.

## Unified canonical registration and service

New Claude registrations use the same domain-separated native proof
as canonical_auth in #30. Existing exact legacy declarations can be
read without rewriting them; the service pins one format and never
falls back during execution. The canonical service now delegates to
RegisteredService, requires the logical session and shared F18 broker,
and no longer exposes a mutable unguarded Service. Its source API
changes accordingly. The legacy laboratory open remains explicitly
separate. Active revocation closes admission before fencing the
pinned F01/F18 account; uncertain writes or outstanding stop requests
retain the owner for reconciliation. The local-account epoch remains
one until permanent-ID revocation policy is redesigned. Codex staged
registration still needs a separate activation reconciliation.

## Claude runtime metadata IPC

HostedClaude owns the existing registered service and the new local
claude-runtime-v1 listener. Requests pin the exact local session,
account and epoch; status has a monotonic revision and a short expiry.
Optional reviewed observations expose only typed capability states,
subscription windows and occupied/max context when independently
attributed to the current native interactive attempt. Unknown values
remain absent. No command, raw terminal output, native thread ID,
SDK payload, secret, automatic compaction or arbitrary attachment
enters this socket. The existing native terminal path remains separate
and continues through the guarded owner. Native polling invalidates
stale metadata on attempt/stage changes; a stable reviewed observation
retains its original expiry. A stop proposal targets the exclusive
registered owner, requires independent local confirmation and is consumed
before closing admission; it is not sign-out or proof of exit.
Drain/recovery remain independent of current credentials. The caller
must drive polling, review and shutdown, and supply actual trusted
native observations. The main executable and GUI have not been
connected; no real launch, socket exchange or test was executed.

## Reviewed observation handoff and bounded host cycle

A trusted local reviewer can stage one typed observation batch, checked against the exact session, pin, attempt and expiry. Replacement clears old data even on rejection; consumption is single-use. The registered service independently rechecks broker and identity before IPC publication. HostedClaude exposes a bounded tick/sample/serve cycle. Changed lifecycle or observation revision invalidates pending stop intents, including local terminal actions. This is a handoff adapter, not an official native measurement source or SDK integration. No tests or builds executed.

Routine host cycles retain a fresh reviewed observation across separate Status and ReadObservation exchanges only while lifecycle and attempt identity match. Original observation expiry is never extended. Stop confirmation requires the current revision and sample deadline; expired pending intents advance revision. Regression source covers stable revisions and changed samples. No native source or runtime validation implied.

Trusted local review can now publish a typed batch directly through HostedClaude, with the registered owner independently checking live broker, session and attempt. The common publication path clears on clock failure, preserves original expiry, and does not retain previous observations after rejected review. Batch limits match IPC; capability evidence must be distinct and no later than the batch, and batch expiry cannot exceed login expiry. The actual native reviewer and executable composition remain external requirements.

The shared IPC client now exposes a single-selection snapshot reducer for GUI consumers. It generates sequenced requests, gates read/stop operations on current status, checks response identity and deadlines, and clears cached data on invalid replies or expiry. Consumers must create a new reducer on account/session selection and clear on transport failure. This does not wire a graphical view or native observation source.

Linux ClaudeRuntimeClient now composes authenticated socket transport with the selection-bound reducer, bounded status/observation refresh, explicit stop intent and withdrawal, and cache invalidation on transport failure. A reply must match the exact outstanding request and is accepted only once. GUI must supply the shared monotonic clock and invoke refresh explicitly; no graphical panel or Windows transport is added here.

The shared IPC client exposes an owned atomic Presentation snapshot for GPUI/Floem consumers: selected account/session, stage, revision, deadline, recovery and stop flags, and optional reviewed observation. Rendering must recheck the deadline; unknown observation remains None. Invalid request generation clears the transport cache. PR31 currently has a separate UI branch; no cross-branch merge or actual graphical panel is included in this change.

Native UI common now includes a feature-gated Claude runtime diagnostic view, linked to Model::diagnostic_lines on Providers. Explicit selection and worker request/completion preserve identity, reject obsolete results, and render reviewed usage/context with unknowns and conservative local deadlines. Frontends still need to configure selection, schedule the worker using the daemon clock, and repaint on completion/expiry; no CLI flag or physical control is added. Kept on PR32 to avoid importing PR31's divergent IPC and daemon changes wholesale.

Both native adapters now accept final --claude-runtime DIR SESSION ACCOUNT in Linux diagnostic-ipc mode, start bounded read-only refresh on entering Providers or explicit Refresh, dispatch off the GUI thread, and repaint on accepted completion. The process-relative SessionClock cannot be shared across processes: the worker derives conservative local deadlines from authenticated reply TTL anchored before each exchange. Synthetic provider rows and controls are hidden for explicit Claude selection. Expiry is checked when rendering; an independent expiry repaint timer and live account discovery remain pending. No stop execution, physical observation source, or Windows support.

Both native adapters schedule a one-shot read-only refresh at the earlier of five seconds and the local snapshot deadline. Failed reads back off for ten seconds; no provider action is retried. The shared generation fences timer callbacks, pending completions and navigation away from Providers; the old sample is cleared before a replacement read, avoiding stale display during slow requests. A disposed Floem signal is checked before timer delivery. Timers use the native GPUI executor and Floem exec_after rather than blocking threads. Account discovery, physical observations and productive host remain pending.

The native diagnostic Providers panel supports an explicit allowlist of 1–16 distinct Claude host targets through final --claude-runtimes DIR SESSION ACCOUNT [DIR SESSION ACCOUNT ...]; the original singular flag remains compatible. Each target must use its own instance directory and a distinct session/account pair. Previous/next controls are selection-revision fenced and invalidate observations, outstanding worker results and timer callbacks before switching. Both adapters reuse the existing read-only worker. This is not automatic registered-account discovery, physical login, or an inference account switch. Catalog discovery and productive authority wiring remain pending.

Canonical registered account discovery is now available to the trusted HostedClaude owner through a bounded paginated read of the latest F01 epoch per account, with provider filtering after epoch resolution. Revoked, non-subscription and unsupported epochs remain distinguishable; all other account authorization is unverified. No vault references, paths or native credentials are returned. The current owner's authority is reviewed before and after the read; registered selection additionally rechecks the exact epoch, scope, unused session, registration and broker before returning. The catalogue still needs authenticated IPC exposure and a consumer in the graphical selector; it does not switch accounts or establish native login.

HostedClaude now binds a separate same-UID claude-catalog-v1 socket alongside runtime IPC, with rollback on partial bind and bounded asynchronous catalog exchange. Requests pin the current owner/session/epoch; pages contain at most 16 ordered canonical accounts, explicit cursor and deadline, no credential data, and no login assertion. Native Providers workers read the first page and display registered/revoked/unsupported/unverified rows independently of usage, clearing catalog state on target changes or expiry. Further pages are supported by the protocol but not yet by GUI controls; selecting a registered account for execution still requires the trusted native selection flow. Catalog calls can occupy the host for up to one second; same-UID hostile processes remain outside diagnostic isolation.

Native Providers now pages the live account catalogue with a bounded 64-page cursor stack, reads the current page on refresh, renders a focused registered row, and exposes previous/next page and account controls. Each action is bound to the displayed generation and row index. A compatible nonrevoked epoch-1 subscription row may open an explicitly configured diagnostic host only when exactly one configured account ID matches; ambiguous matches use the original target selector. The destination independently verifies account/session; no native authority, credentials or conversation context transfers. Catalog deadlines participate in wake scheduling. An empty reviewed observation source no longer interrupts routine runtime IPC; malformed review still fails closed, and stopping status no longer advances revision every tick. No execution performed.

The pinned Linux integration exposes open_hosted: explicit canonical epoch/session, shared F18 owner, process-pinned UI and native platform are composed with both authenticated metadata listeners. Partial listener bind failure stops admission and returns the retained native owner/revocation handle. HostedClaude::run_until drives bounded foreground cycles, observes shutdown between cycles, drains on errors, preserves original and cleanup failures, and never approves stop intents automatically. Explicit recovery and close retain unresolved ownership; malformed peer exchanges do not kill the native owner. The executable exposes read-only lab-claude-status and lab-claude-catalog (optional cursor) against an already-running host. ReviewedObserver now pins attempt identity even without context metrics. A concrete official-login authority, atomic launcher, native human UI and physical telemetry producer still must be provided by the real application; no synthetic provider startup path is added.
