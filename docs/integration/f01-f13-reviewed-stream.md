# F01/F13 — reviewed visible text streaming

The pinned decoder now supports an opt-in principal review of assistant text.
A review returns a sanitized cumulative replacement or omits the item.
The raw fragment is never published by the transport. The host must review
across fragment boundaries, not merely filter individual fragments.
Only agent-message deltas and completed agent-message items participate.
The transport checks the accepted turn, item lifecycle and evidence
before recording a replacement. Omission clears a previous preview.
The bounded buffer retains at most 128 items and 4 MiB of reviewed text,
with 64 KiB per item. Public IDs use the existing deterministic history
message derivation, allowing later exact history readback. No reasoning,
command output, file output, user prompt or raw provider ID is projected.

The daemon's recorded poll returns a replacement snapshot only after
the accepted turn receipt is persisted. It does not expose a live IPC
endpoint. The default Host implementation withholds all text; the actual
principal redaction/authorization review must be connected before enabling.
Preview text is not a canonical message or proof of a terminal run.

## Completed assistant messages

The daemon exposes an explicit final-batch digest for local-storage review.
The digest binds the run, native thread, accepted turn, reviewed message
IDs and exact bodies, including the omitted-completed count. Only a
confirmed completed native turn and an unexpired matching review can
store assistant items. SQLite verifies the existing canonical turn
receipt inside the same transaction as the messages; changed receipts
or message bodies fail closed. No incomplete previews, failed or
interrupted turn text, reasoning or tool output is written by this route.
Deterministic IDs are shared with reviewed history import; incompatible
body reviews or order conflicts require reconciliation, not duplication.
This is not a canonical run terminal producer or a live authenticated
IPC/UI route. The trusted principal must supply redaction and storage
review. Regression tests cover replacement, withholding, immutable
completion, exact turn receipt and replay; not executed.

## Atomic terminal publication

ProviderTerminalDraft and append_provider_terminal extend the existing
history transaction: verify the exact saved session/account/capability
and native turn receipt, require the current canonical Model state and
expected sequence, then append only approved completed assistant
messages and the terminal run event in one transaction. The canonical
event uses the local guarded clock and stored correlation/owner, not
an IPC-supplied event. Completed, Failed and native Interrupted (mapped
to Cancelled) are supported. Unknown stays in reconciliation; the
canonical Interrupted state remains reserved for recovery. Failed or
cancelled turns cannot copy partial text. A stale predecessor, mismatched
turn or expired review rolls back the transaction. No new schema or
automatic replay after an uncertain commit. Tests written, not run.
The exact native turn receipt is persisted separately before this
transaction. An existing terminal or unresolved tool/approval requires
the owning state machine's reconciliation, not a bypass.
