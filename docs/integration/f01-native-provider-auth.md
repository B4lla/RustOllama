# Native provider account lifecycle

First step: canonical native subscription account bindings reserve the native- reference namespace, use an opaque non-secret digest of reviewed identity/profile generation, and retain exact historical revocation. Trusted host must independently authenticate before recording. Same receipt retries only at the expected successor epoch; a revoked native proof cannot create a new epoch. Generic vault references cannot impersonate native bindings. No new SQL schema or secret store. The digest is not a grant. Different provider IDs cannot overwrite a native account slot. One regression added, not executed.

```sh
cargo test -p ai-persistence --test provider_metadata
```

## Native composition

Linux opt-in canonical-provider-host composes the existing published Codex profile journal with F01. Register only after completed native OAuth activation and fresh independent identity/entitlement review; do not create a second OAuth client. Reconnect requires live project scope, exact account epoch, current capability digest, saved session/thread and the existing checkpoint restore gate. This restores logical Book/Pool state, not a live process. Revocation commits F01 first then native journal, preserving denial across partial failure. Physical Codex logout wrapper invokes the existing dedicated cgroup child only after both fences and no held worker; host retains central broker/exit review. Claude registration and admission review use the existing official-isolated native authority and Pin; local epoch revocation never claims physical sign-out. No default host or fabricated authentication; actual UI entrypoints, native Claude logout, concrete credential-authority composition and live reconnect remain pending. No subprocess or tests executed.

```sh
cargo test -p ai-daemon --features canonical-provider-host --lib
```
