# F01/F13 — official onboarding registration

The existing official Codex login owner can now await a canonical database
registration while its independently published profile claim remains held.
The original synchronous callback API is preserved. The async callback is
bounded by the login deadline and transport timeout; claim, anchor, authority,
clock and child cleanup are checked again before local activation. Cancellation
or uncertain database commit does not release the durable profile claim.

The Linux daemon adapter stages an F01 subscription account only from the
official non-clone registration receipt and matching independently staged native
registry reference, after checking OS owner and shared F18 inventory. Exact
database readback is required. Receipt evidence binds the account, epoch, claim,
native identity/profile, registry reference and registration time. No raw OAuth
token, email or provider credential is read or copied. A saved F01 account is
metadata, not proof of login: final published Ready plus independent fresh
authority are required for admission. Re-enrollment uses a new account ID
because F18 revocation and Codex profile tombstones are permanent.

Remaining: concrete native registrar and Host (including independent readback,
OS isolation and browser opening), persistent mapping to capability negotiation,
supervisor and authenticated UI/IPC, physical logout and reconciliation. The
adapter is not exposed as a new CLI and cannot independently log in. No new
schema, dependencies, tests executed or provider contact.

Validation later: cargo test -p ai-persistence --test provider_metadata;
cargo test -p ai-provider-gateway --lib;
cargo test -p ai-daemon --features codex-provider-service --lib.
