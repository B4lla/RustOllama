# Canonical provider receipt reconciliation

Restores the missing canonical save_provider_session SQL. Exact account epoch lookup omits credential references. New turn admission requires the saved capability revision to still be current; a newly negotiated revision cannot silently rebind a historical session. Bounded usage batch is atomic, uses exact run/session, retains unknown and zero distinctly, rejects duplicate evidence per metric on new writes, and permits exact receipt replay without appending. The v22 schema does not distinguish provider-reported from measured observations; do not coerce reported counters or account quotas into measured run counters. No remote login, billing or reconnect is performed.

```sh
cargo test -p ai-persistence --test provider_metadata
```

Two new regression sources, not executed.
