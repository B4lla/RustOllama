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
