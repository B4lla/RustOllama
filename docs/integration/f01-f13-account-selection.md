# F01/F13 explicit account selection and switching

The opt-in Linux daemon adapter resolves exact project/session scope, account
epoch, subscription, F18 availability, anchored idle profile and current
capability digest/revision. First selection registers a fresh Book segment,
never a provider worker. An account switch uses the existing durable
no-transfer journal transaction; it requires distinct logical sessions
and accounts, exact trusted source-native reference, unused destination,
current Book and independent source/target reviews. Historical binding
is immutable. Neither credentials nor transcript are copied. The target
must be physically admitted and bound later; no native ID is synthesized.

The host must serialize F01/F18/Book/journal access, produce trusted reviews,
and retain the logical-session-to-segment mapping. First selection is not
durable until admission. Switch publication and Book recovery are existing
gateway operations, not a transaction spanning SQLite and the journal.
No authenticated IPC, UI activation, native login or supervisor is supplied.
No API billing fallback or automatic account switching.

Validation later: cargo test -p ai-persistence --test provider_metadata;
cargo test -p ai-daemon --features codex-provider-service --lib;
cargo test -p ai-provider-gateway --lib.

## Native session and active-turn receipts

The daemon can now persist the verified native thread after the pinned
decoder and Book binding agree; a quiet thread is required. The session
receipt is immutable. A subsequent accepted active native turn may be
recorded using the exact current run, account and capability mapping.
Exact receipt readback is idempotent, and mismatches are rejected.
This does not capture turns which finish inside the same transport poll:
event-time persistence/reconciliation is still required. The caller must
invoke bind_session before dispatch and bind_active_turn on accepted ACK;
no product dispatcher/IPC is enabled by these adapters. Regression tests
were written for scope, revision and exact turn readback, not executed.

## Accepted turn across a single poll

A single dispatch now retains its one accepted native turn receipt across
terminal, separately from the active protocol turn. A bounded daemon poll
collects validated evidence references and records the exact turn before
returning progress. The canonical run must not be finalized first. Failed
I/O or persistence requires reconciliation, not automatic replay. Quota
refresh is unavailable after terminal. Receipts are in memory until the
canonical write succeeds; a crash before that write still needs recovery.
No text stream or durable terminal event producer is connected here.

## Reviewed native history to F01

The daemon imports a complete, explicitly approved and sanitized history
batch from the existing pinned history-text reader. It checks the exact
lease, session, connection, native thread, binding and expiry. F01 verifies
live project/session and immutable account/capability/thread binding inside
one transaction, with at most 1024 messages/4 MiB, distinct deterministic
IDs, monotonic receipt order and exact replay. A conflict rolls back the
whole batch. Import time is used for local timestamps, not untrusted vendor
timestamps. It does not import reasoning, tools, images or unreviewed
content, nor deduplicate independent local messages by body. This is
explicit history import, not live text streaming. Physical authority,
IPC and UI still need to be connected. Tests written, not run.
