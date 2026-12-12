# Cancellation provenance and restore audit

Follow-up to migration 13. Current and candidate inventory compare cause
as well as terminal projection/history. Only an exact restore quarantine
may turn a queued job into cancelled; operator cancellation at the same
timestamp is not equivalent. Running to unknown requires no cancellation
cause. Retain the old bounded inventory and history prefix comparison.
Expose cause via explicit lab-check-cancel-reason, without changing the
existing CLI list wire format consumed by UI. Correct invalid-schema test
fixtures for v13. No execution, compilation, tests or CI performed.
