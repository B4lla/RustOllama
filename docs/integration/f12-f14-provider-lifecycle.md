# Shared provider lifecycle integration

Sources: #11 d4d095c76d601b33c2708d9c82057b487499c7a8; #24 6e63eb21a28f26ce629d77a4c20a7851e3eb3682. Preserve the F18 credential broker/vault from
develop (including subsequent formatting and fixes), plus the existing
gateway Binding, Run and structured Claude Query. Codex adds the versioned
wire decoder, journal, retained process, history, compaction, telemetry and
supervised lifecycle; the legacy direct routes remain explicitly opt-in.
Claude human CLI remains separate from its SDK Query and the model tool broker.
Native profile maintenance is wired into the Linux daemon behind
claude-profile-lab; the generic service is exposed behind claude-session-lab.
Its admission now checks the exact live F01 conversation/project/owner,
rather than only the supplied owner. The instance lease remains held.
No credential bytes, human approval, physical launch or provider login are
inferred from metadata. F18 still requires a concrete authority adapter;
no auto-start or fallback adapter.

Pending: reconcile #11 history import with canonical F01 history;
real broker Authority adapters, process and UI/IPC acceptance, Windows ACLs,
Cargo.lock resolution (new optional/target dependencies), format and tests.
No builds or CI executed.

```sh
cargo test -p ai-provider-gateway --all-features
cargo test -p ai-daemon --features claude-profile-lab --test claude_profile_lifecycle
cargo test -p ai-daemon --features claude-session-lab
```
