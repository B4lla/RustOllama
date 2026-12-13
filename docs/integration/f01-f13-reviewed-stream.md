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
