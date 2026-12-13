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

## Explicit maintenance of a retained Codex conversation

The gateway exposes a read-only parked checkpoint review after the
physical child/group and published retained claim are checked.
The daemon creates a 60-second-or-shorter confirmation tied to that
checkpoint, native thread, account epoch, worker, model/capability and
an already registered distinct maintenance run in the same live F01
session/project. Occupied context is intentionally unknown in the preview.
The consumed confirmation rechecks canonical scope and the retained
route, then delegates to the existing exclusive manual compaction
Gate/Book and pinned wire implementation. The independently supplied
host review must verify context, idle status and native effects.
The approval expiry can only be shortened. After the operation the
new retained checkpoint and canonical session are rechecked. Results
distinguish completion with/without measurement and no reduction;
no cumulative token count is relabelled as context. No automatic retry,
new thread, provider session/turn receipt, or terminal record is
fabricated. The principal must still drive the actual maintenance
owner, record its canonical run terminal and connect the UI control.
No execution or validation was performed.

## Canonical maintenance result

The F01 maintenance-specific metadata operation requires the same live
canonical project/session and saved provider account/capability/thread,
a distinct previous terminal run, a separate current Model run with the
expected sequence and no native chat-turn binding. The preflight is
repeated inside the terminal transaction. The native driver only calls
it after reviewed manual completion and a new retained checkpoint;
unknown or failed effects are not converted into successful maintenance.
The local guarded clock and approval expiry fence the transaction.
Completed measured/unmeasured and no-reduction remain distinct in the
returned CompactResult. The durable run event records completion only;
before/after context values, exact compaction outcome and checkpoint
evidence still need a dedicated durable schema. No tests or provider
effects were executed.
