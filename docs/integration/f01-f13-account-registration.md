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

## Management adapters

The registrar now runs only after the actual official receipt is available.
The catalog reconciles exact F01 account epoch, anchored journal status and
F18 inventory; mismatches are surfaced as reconciliation-required, not
ready or logged out. ReadyProfile does not certify network login.

Explicit idle revocation first disables the account centrally via F18,
then records F01 revocation and publishes the local journal revocation.
Any failure after the first effect is reconciliation-required; no replay.
A grant stop request or existing/retired worker is not physical cleanup.
The separate official Linux logout wrapper requires all three revocations,
no held profile/workers and the existing cgroup/independent host reviews;
it does not assert server-wide token revocation or delete a profile.
The active-run retirement path, concrete registrar/host and Windows remain
unwired. No automatic account rotation, API fallback, build or tests.

## Reconciled OAuth publication
The shared canonical OAuth controller now uses the reviewed external
registrar stage from #32. Staging no longer inserts a generic F01 account
before native activation. Only the subsequent canonical publication
writes the native proof/epoch, with exact retry semantics. The controller
requires the central F18 broker at launch, native finish and publication;
the intent executor checks it before normal effects, while cancel/abort
remain available for cleanup. The caller must retain the same anchored
broker and serialize it throughout each effect. The registrar is still
independent and must read back the actual central record and activation
anchor. The new API requires adaptation of any downstream callers.
Uncertain post-publication state is reconciliation, not automatic retry.
No real OAuth or external registrar was executed.
