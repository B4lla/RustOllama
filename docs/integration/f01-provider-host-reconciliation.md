# Canonical provider receipt reconciliation

Restores the missing canonical save_provider_session SQL. Exact account epoch lookup omits credential references. New turn admission requires the saved capability revision to still be current; a newly negotiated revision cannot silently rebind a historical session. Bounded usage batch is atomic, uses exact run/session, retains unknown and zero distinctly, rejects duplicate evidence per metric on new writes, and permits exact receipt replay without appending. The v22 schema does not distinguish provider-reported from measured observations; do not coerce reported counters or account quotas into measured run counters. No remote login, billing or reconnect is performed.

```sh
cargo test -p ai-persistence --test provider_metadata
```

Two new regression sources, not executed.

## Gateway host adapter

Opt-in Linux canonical-provider-host bridges trusted existing gateway ThreadBinding/AccountSnapshot/Negotiated into exact project-bound F01 session and turn receipts. Revalidate gateway selection, subscription, canonical epoch, project/conversation/run and capability digest before recording; opaque thread is pinned. No automatic registration, account switch, login, dispatch or reconnect. Existing Claude manual service still requires its independently authenticated authority and explicit thread/turn integration; this adapter is not yet invoked by its physical worker or Codex transport. Usage import accepts only run-level unknown/estimated/measured observations supported by v22; reported and not-applicable fail closed, thread totals and account quota are not converted. Additive feature, one regression source, not run.

```sh
cargo test -p ai-daemon --features canonical-provider-host --lib canonical_provider
```
