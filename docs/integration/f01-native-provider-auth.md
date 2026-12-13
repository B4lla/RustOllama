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

## Claude physical service entrypoint

With both canonical-provider-host and claude-session-lab, CanonicalService::open uses the original native dispatcher/IPC service only after the canonical epoch and fresh independent native login are checked under the same retained F01 lease. The authority is pinned across repeat observations; changed generation or login evidence cannot be swapped at catalog selection. revoke_and_stop first fences the exact canonical account, then closes native admission, also on uncertain storage failure. Existing explicit laboratory entrypoint remains unchanged. Drain and native logout still require independent cleanup; no credentials deleted. Added one proof identity regression, not executed.

```sh
cargo test -p ai-daemon --features canonical-provider-host,claude-session-lab --lib
```

## Explicit Codex OAuth controller

Linux canonical-provider-host now owns a borrow of the unique F01 Instance and gated JournalLogin. Fresh slot preflight, initialize/read empty/start confirmed/open browser confirmed/poll/read authenticated account/finish native/publish F01 are separate typed transitions. No URLs or secrets are exported, no automatic browser opening. Native registration retains the original central authority and protected anchor protocol; F01 is only published after Ready readback and fresh independent review. Cancellation/abort keep native reconciliation semantics; no automatic release or login retry. A crash between native and F01 publication is recovered through the existing register_codex exact Ready review, not another OAuth launch. UI action bridge and concrete central authority still required. One pure transition regression, not executed.

## Native account selection (offline)

Shared GPUI/Floem service review permits Previous/Next inspection of exact account ID + epoch in the loaded canonical snapshot. Selected detail filters saved sessions by exact account and provider, distinguishes revoked rows and unauthenticated saved accounts, and clears on refresh/cancel/navigation. Stale revision actions are rejected. No synthetic selection is promoted to a native credential or action; first page only. This is inspection, not live account switching, login or logout controls. Added snapshot-selection regression, not executed.
