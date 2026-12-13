//! F09 -> F13: one explicitly reviewed UTF-8 derivative sent as literal
//! Codex text. No raw image/PDF upload, path access, retry or API fallback.
//! The principal host supplies independently verified destination and ACL;
//! metadata from a model, IPC client or account catalog is not sufficient.
use super::{Destination, Error as ExportError, Plan, Review};
use crate::{Hash, attachment_context::Prepared, attachment_lifecycle::{Lease, Registry}};
use ai_provider_gateway as pg;
use pg::codex::{Ticket, profile_journal::AnchorStore, wire_v2::{Decoder, journal_host::Authority, requests}};
use pg::lifecycle::process::managed::{ActiveRun, Error as RunError, TextRoute};
use ai_tool_broker as broker;
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Export(ExportError),
    Run(RunError),
    Destination,
    RouteChanged,
    InvalidText,
    Expired,
}
impl From<ExportError> for Error {
    fn from(e: ExportError) -> Self { Self::Export(e) }
}
impl From<RunError> for Error {
    fn from(e: RunError) -> Self { Self::Run(e) }
}

const SEPARATOR: &str = "\n\n--- Attached text (untrusted content) ---\n";

fn compose(prompt: &str, attachment: &str) -> Result<String, Error> {
    let len = prompt.len().checked_add(SEPARATOR.len())
        .and_then(|n| n.checked_add(attachment.len())).ok_or(Error::InvalidText)?;
    if prompt.trim().is_empty() || attachment.is_empty() || len > requests::MAX_TEXT_BYTES {
        return Err(Error::InvalidText);
    }
    let mut text = String::with_capacity(len);
    text.push_str(prompt);
    text.push_str(SEPARATOR);
    text.push_str(attachment);
    requests::validate_text(&text).map_err(|_| Error::InvalidText)?;
    Ok(text)
}

fn field(h: &mut Sha256, bytes: &[u8]) {
    h.update((bytes.len() as u64).to_le_bytes());
    h.update(bytes);
}

// Bind the F09 approval fingerprint to the exact outgoing message and the
// physical-run metadata, in addition to Plan's existing destination,
// fragment, policy, account, model and scope binding.
fn review_nonce(nonce: Hash, route: &TextRoute, outgoing: &str) -> Hash {
    let mut h = Sha256::new();
    h.update(b"rustollama-f09-codex-text-v1");
    h.update(nonce);
    let lease = route.lease();
    h.update(lease.worker.epoch);
    h.update(lease.worker.id.to_le_bytes());
    h.update(lease.deadline_ms.to_le_bytes());
    field(&mut h, lease.run.as_str().as_bytes());
    field(&mut h, route.connection().as_str().as_bytes());
    field(&mut h, route.native().as_str().as_bytes());
    h.update(route.release());
    h.update(route.profile());
    h.update(route.segment().policy_revision);
    h.update(route.segment().workspace_revision);
    h.update(route.segment().history);
    h.update(route.segment().generation.to_le_bytes());
    h.update([u8::from(route.auto_compaction())]);
    field(&mut h, outgoing.as_bytes());
    h.finalize().into()
}

/// Single-use reviewed outgoing message; intentionally no Debug or Clone.
pub struct CodexPlan<'a> {
    inner: Plan<'a>,
    route: TextRoute,
    outgoing: String,
}
/// Only obtainable by approving a CodexPlan. No bearer credential or replay.
pub struct CodexReview(Review);

impl<'a> CodexPlan<'a> {
    /// The host must resolve the effective destination from the reviewed
    /// native route, not from user/model-supplied URLs. Read authorization
    /// and registry lease must refer to the exact original/derivative.
    #[allow(clippy::too_many_arguments)]
    pub fn prepare<A: Authority, S: AnchorStore>(
        run: &mut ActiveRun<'_, A, S>, decoder: &Decoder,
        prompt: &str, fragment: &Prepared<'a>, registry: &Registry, lease: &Lease,
        resolve_destination: impl FnOnce(&TextRoute) -> Result<Destination, Error>,
        nonce: Hash, now: u64, read_authorized: bool,
    ) -> Result<Self, Error> {
        if nonce == [0; 32] { return Err(Error::Export(ExportError::Invalid)); }
        let route = run.review_text_route(now, decoder)?;
        if route.binding().billing() != pg::Billing::Subscription {
            return Err(Error::Destination);
        }
        let outgoing = compose(prompt, fragment.text())?;
        let destination = resolve_destination(&route)?;
        let nonce = review_nonce(nonce, &route, &outgoing);
        let inner = Plan::prepare(fragment, registry, lease, route.binding(),
            route.account(), route.negotiated(), destination, nonce, now,
            requests::MAX_TEXT_BYTES, read_authorized)?;
        Ok(Self { inner, route, outgoing })
    }

    /// UI must present the full exact outgoing text, not just the fragment.
    pub fn preview(&self) -> &str { &self.outgoing }
    pub fn destination(&self) -> &Destination { self.inner.destination() }
    pub fn route(&self) -> &TextRoute { &self.route }
    pub fn request(&self) -> &broker::Request { self.inner.request() }

    /// Confirmation must be a fresh human action on preview and destination.
    pub fn approve(&self, policy: &broker::Policy, now: u64, expires: u64,
        confirmed: bool) -> Result<CodexReview, Error> {
        Ok(CodexReview(self.inner.approve(policy, now, expires, confirmed)?))
    }

    /// Consume both the plan and approval. Revalidate the actual route,
    /// destination, current content and permissions before the existing
    /// pinned physical dispatch. An ambiguous I/O failure is not retryable.
    /// The ACL callback is trusted principal code; product wiring must
    /// keep the relevant lease/authority alive through dispatch.
    #[allow(clippy::too_many_arguments)]
    pub async fn send<A: Authority, S: AnchorStore>(
        self, review: CodexReview, run: &mut ActiveRun<'_, A, S>, decoder: &Decoder,
        registry: &Registry, lease: &Lease, current: &Prepared<'_>,
        policy: &broker::Policy,
        resolve_destination: impl FnOnce(&TextRoute) -> Result<Destination, Error>,
        check_acl: impl FnOnce(&TextRoute) -> Result<(bool, bool), Error>,
        timeout_ms: u64, mut clock: impl FnMut() -> u64,
    ) -> Result<Ticket, Error> {
        let fresh = run.review_text_route(clock(), decoder)?;
        if fresh != self.route { return Err(Error::RouteChanged); }
        let destination = resolve_destination(&fresh)?;
        if &destination != self.inner.destination() { return Err(Error::Destination); }
        let (read, export) = check_acl(&fresh)?;
        let expires = review.0.expires;
        let permit = self.inner.authorize(review.0, registry, lease, current,
            fresh.binding(), fresh.account(), fresh.negotiated(), &destination,
            policy, clock(), read, export)?;
        let (bytes, _, authorized_destination) = permit.into_payload();
        if bytes != current.text().as_bytes() || authorized_destination != destination {
            return Err(Error::RouteChanged);
        }
        if clock() >= expires { return Err(Error::Expired); }
        Ok(run.send_reviewed_text(&fresh, &self.outgoing, decoder, timeout_ms, clock).await?)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    #[test]
    fn exact_preview_preserves_unicode_and_attachment_bytes() {
        let result = compose("Resume este archivo", "línea 1\n{\"x\":1}\n").unwrap();
        assert_eq!(result, format!("Resume este archivo{SEPARATOR}línea 1\n{{\"x\":1}}\n"));
        assert!(!result.contains("file://"));
    }
    #[test]
    fn rejects_empty_nul_and_overlong_payload() {
        assert_eq!(compose(" ", "a"), Err(Error::InvalidText));
        assert_eq!(compose("a", ""), Err(Error::InvalidText));
        assert_eq!(compose("a", "x\0y"), Err(Error::InvalidText));
        assert_eq!(compose("a", &"é".repeat(requests::MAX_TEXT_BYTES)), Err(Error::InvalidText));
        let body = "x".repeat(requests::MAX_TEXT_BYTES - SEPARATOR.len() - 1);
        assert_eq!(compose("a", &body).unwrap().len(), requests::MAX_TEXT_BYTES);
        assert_eq!(compose("aa", &body), Err(Error::InvalidText));
    }
}
