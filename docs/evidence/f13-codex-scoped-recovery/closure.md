# Scoped recovery after failed Codex admission

Implemented: exact published anchor, run, profile generation and segment; staged Pool/Book retirement and history recovery; explicit never-launched path; independent physical/effects/registry/history evidence persisted and replay-checked. Recovery increments credential generation and leaves the account revoked. No automatic replay, login or native mapping restoration. Restart route requires absent logical session and independent authority. Claimed launches require physical retirement first. Ambiguous publication preserves live state and blocks composed access.

Validation: regression assertions written; not compiled or executed here. Still pending: concrete Credential Broker #18 authority, daemon/chat dispatch, physical containment before exec, independent protected-anchor reconciliation, cross-platform execution and end-to-end validation. Legacy APIs are not removed.

Additional regression cases: recovery CAS failure does not replace Pool/Book; fresh process epoch recovers a published reservation only with no logical session; a claimed launch cannot be abandoned as never started. Written, not executed.
