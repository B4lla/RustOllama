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
