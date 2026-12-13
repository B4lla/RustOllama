# F01/F13 live Codex usage service

Reuses the canonical v44 account/session APIs and ActiveRun from #11/#30. The
principal Linux host supplies its authenticated UID and the independently
established F01 account epoch/capability mapping. It verifies active project,
conversation, session, run, account, subscription, exact native reference,
capability digest/revision, runtime negotiation/generation and profile root
before projecting usage or issuing one explicit quota refresh. No separate
provider process, catalog, credential store or automatic account fallback.

The service is opt-in via codex-provider-service. The returned serializable
view separates thread cumulative tokens, last reported model-call tokens,
context-window maximum and fresh account quota. Unknown/stale stays unknown;
no aggregate per-run usage, invented reset, cost or balance. No raw provider
thread ID, credential ref, evidence or process metadata crosses this view.
Quota refresh is denied while the owner cannot accept another RPC; existing
owner polling is required to receive the actual response.

F09 integration correction: generic inference export still follows existing
policy; native agent export is admitted only for Codex subscription (the
previous Inference-only check rejected the actual native-agent route).

Remaining: establish the verified mapping at real login/admission with F18,
wire daemon owner lifecycle and authenticated IPC/UI, implement Windows
scope resolver, durable historical observations with correct semantics,
Claude authorized modality, multi-account supervisor and physical tests.
This adapter is not a login, IPC endpoint or completed product flow.
No changes to SQL schema and no validation executed. Commands:
cargo test -p ai-daemon --features codex-provider-service --lib
cargo test -p ai-context-engine --features export-lab --lib
cargo test -p ai-provider-gateway --lib
