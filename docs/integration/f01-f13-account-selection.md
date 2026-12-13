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
