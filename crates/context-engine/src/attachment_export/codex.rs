//! F09 -> F13: one explicitly reviewed UTF-8 derivative sent as literal
//! Codex text. No raw image/PDF upload, path access, retry or API fallback.
//! The principal host supplies independently verified destination and ACL;
//! metadata from a model, IPC client or account catalog is not sufficient.
use super::{Destination, Error as ExportError, Plan, Review};
use crate::{
    Hash,
    attachment_context::Prepared,
    attachment_lifecycle::{Lease, Registry},
};
use ai_provider_gateway as pg;
use ai_tool_broker as broker;
use pg::codex::{
    Ticket,
    profile_journal::AnchorStore,
    wire_v2::{Decoder, journal_host::Authority, requests},
};
use pg::lifecycle::process::managed::{ActiveRun, Error as RunError, TextRoute};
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
    fn from(e: ExportError) -> Self {
        Self::Export(e)
    }
}
impl From<RunError> for Error {
    fn from(e: RunError) -> Self {
        Self::Run(e)
    }
}

const SEPARATOR: &str = "\n\n--- Attached text (untrusted content) ---\n";
pub const MAX_ATTACHMENTS: usize = 8;

/// The host resolves these from reviewed F09 objects, never raw paths or
/// a model-supplied list. No bytes are loaded by this adapter.
pub struct Attachment<'a, 'b> {
    pub fragment: &'b Prepared<'a>,
    pub lease: &'b Lease,
}

fn compose(prompt: &str, attachments: &[&str]) -> Result<String, Error> {
    if prompt.trim().is_empty() || attachments.is_empty() || attachments.len() > MAX_ATTACHMENTS {
        return Err(Error::InvalidText);
    }
    let mut len = prompt.len();
    for attachment in attachments {
        if attachment.is_empty() {
            return Err(Error::InvalidText);
        }
        len = len
            .checked_add(SEPARATOR.len())
            .and_then(|n| n.checked_add(attachment.len()))
            .ok_or(Error::InvalidText)?;
        if len > requests::MAX_TEXT_BYTES {
            return Err(Error::InvalidText);
        }
    }
    let mut text = String::with_capacity(len);
    text.push_str(prompt);
    for attachment in attachments {
        text.push_str(SEPARATOR);
        text.push_str(attachment);
    }
    requests::validate_text(&text).map_err(|_| Error::InvalidText)?;
    Ok(text)
}

fn distinct(attachments: &[Attachment<'_, '_>]) -> bool {
    attachments.iter().enumerate().all(|(i, a)| {
        !attachments[..i].iter().any(|b| {
            a.fragment.original() == b.fragment.original()
                && a.fragment.derivative() == b.fragment.derivative()
        })
    })
}

fn field(h: &mut Sha256, bytes: &[u8]) {
    h.update((bytes.len() as u64).to_le_bytes());
    h.update(bytes);
}

// Bind the F09 approval fingerprint to the exact outgoing message and the
// physical-run metadata, in addition to Plan's existing destination,
// fragment, policy, account, model and scope binding.
fn review_nonce(nonce: Hash, route: &TextRoute, outgoing: &str, ordinal: usize) -> Hash {
    let mut h = Sha256::new();
    h.update(b"rustollama-f09-codex-text-v1");
    h.update(nonce);
    h.update((ordinal as u64).to_le_bytes());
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
    plans: Vec<Plan<'a>>,
    route: TextRoute,
    outgoing: String,
}
/// All per-fragment approvals belong to the same exact ordered preview.
pub struct CodexReview(Vec<Review>);
impl CodexReview {
    pub fn expires_ms(&self) -> Option<u64> {
        self.0.iter().map(|r| r.expires).min()
    }
}

impl<'a> CodexPlan<'a> {
    /// The host must resolve the effective destination from the reviewed
    /// native route, not from user/model-supplied URLs. Each read grant and
    /// registry lease must refer to the exact original/derivative.
    #[allow(clippy::too_many_arguments)]
    pub fn prepare<A: Authority, S: AnchorStore>(
        run: &mut ActiveRun<'_, A, S>,
        decoder: &Decoder,
        prompt: &str,
        attachments: &[Attachment<'a, '_>],
        registry: &Registry,
        resolve_destination: impl FnOnce(&TextRoute) -> Result<Destination, Error>,
        mut check_read: impl FnMut(&TextRoute, &Prepared<'_>) -> Result<bool, Error>,
        nonce: Hash,
        now: u64,
    ) -> Result<Self, Error> {
        if nonce == [0; 32] {
            return Err(Error::Export(ExportError::Invalid));
        }
        if attachments.is_empty() || attachments.len() > MAX_ATTACHMENTS || !distinct(attachments) {
            return Err(Error::InvalidText);
        }
        let route = run.review_text_route(now, decoder)?;
        if route.binding().billing() != pg::Billing::Subscription {
            return Err(Error::Destination);
        }
        let texts: Vec<_> = attachments.iter().map(|a| a.fragment.text()).collect();
        let outgoing = compose(prompt, &texts)?;
        let destination = resolve_destination(&route)?;
        let mut plans = Vec::with_capacity(attachments.len());
        for (i, a) in attachments.iter().enumerate() {
            let read = check_read(&route, a.fragment)?;
            let nonce = review_nonce(nonce, &route, &outgoing, i);
            plans.push(Plan::prepare(
                a.fragment,
                registry,
                a.lease,
                route.binding(),
                route.account(),
                route.negotiated(),
                destination.clone(),
                nonce,
                now,
                requests::MAX_TEXT_BYTES,
                read,
            )?);
        }
        Ok(Self {
            plans,
            route,
            outgoing,
        })
    }

    /// UI must present the full exact outgoing text, not just the fragments.
    pub fn preview(&self) -> &str {
        &self.outgoing
    }
    pub fn destination(&self) -> &Destination {
        self.plans[0].destination()
    }
    pub fn route(&self) -> &TextRoute {
        &self.route
    }
    /// Request list is ordered exactly as the rendered attachments.
    pub fn requests(&self) -> impl Iterator<Item = &broker::Request> {
        self.plans.iter().map(Plan::request)
    }

    /// Confirmation must be a fresh human action on preview and destination.
    /// If one grant fails, no batch review is returned.
    pub fn approve(
        &self,
        policy: &broker::Policy,
        now: u64,
        expires: u64,
        confirmed: bool,
    ) -> Result<CodexReview, Error> {
        let grants = self
            .plans
            .iter()
            .map(|p| p.approve(policy, now, expires, confirmed))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(CodexReview(grants))
    }

    /// Consume every plan/approval and verify every current fragment before
    /// issuing the sole physical turn. Failure on any item sends no bytes.
    /// The trusted host must keep its lease/authority alive through dispatch;
    /// neither this library nor a delimiter is a prompt-injection sandbox.
    #[allow(clippy::too_many_arguments)]
    pub async fn send<A: Authority, S: AnchorStore>(
        self,
        review: CodexReview,
        run: &mut ActiveRun<'_, A, S>,
        decoder: &Decoder,
        registry: &Registry,
        current: &[Attachment<'_, '_>],
        policy: &broker::Policy,
        resolve_destination: impl FnOnce(&TextRoute) -> Result<Destination, Error>,
        mut check_acl: impl FnMut(&TextRoute, &Prepared<'_>) -> Result<(bool, bool), Error>,
        timeout_ms: u64,
        mut clock: impl FnMut() -> u64,
    ) -> Result<Ticket, Error> {
        if current.len() != self.plans.len()
            || review.0.len() != self.plans.len()
            || !distinct(current)
        {
            return Err(Error::RouteChanged);
        }
        let fresh = run.review_text_route(clock(), decoder)?;
        if fresh != self.route {
            return Err(Error::RouteChanged);
        }
        let destination = resolve_destination(&fresh)?;
        if &destination != self.destination() {
            return Err(Error::Destination);
        }
        let expires = review
            .0
            .iter()
            .map(|r| r.expires)
            .min()
            .ok_or(Error::Expired)?;
        for ((plan, grant), a) in self.plans.into_iter().zip(review.0).zip(current) {
            let (read, export) = check_acl(&fresh, a.fragment)?;
            let permit = plan.authorize(
                grant,
                registry,
                a.lease,
                a.fragment,
                fresh.binding(),
                fresh.account(),
                fresh.negotiated(),
                &destination,
                policy,
                clock(),
                read,
                export,
            )?;
            let (bytes, _, authorized_destination) = permit.into_payload();
            if bytes != a.fragment.text().as_bytes() || authorized_destination != destination {
                return Err(Error::RouteChanged);
            }
        }
        if clock() >= expires {
            return Err(Error::Expired);
        }
        Ok(run
            .send_reviewed_text_until(&fresh, &self.outgoing, expires, decoder, timeout_ms, clock)
            .await?)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    #[test]
    fn exact_preview_preserves_unicode_and_attachment_bytes() {
        let result = compose("Resume este archivo", &["línea 1\n{\"x\":1}\n"]).unwrap();
        assert_eq!(
            result,
            format!("Resume este archivo{SEPARATOR}línea 1\n{{\"x\":1}}\n")
        );
        assert!(!result.contains("file://"));
    }
    #[test]
    fn rejects_empty_nul_and_overlong_payload() {
        assert_eq!(compose(" ", &["a"]), Err(Error::InvalidText));
        assert_eq!(compose("a", &[""]), Err(Error::InvalidText));
        assert_eq!(compose("a", &["x\0y"]), Err(Error::InvalidText));
        assert_eq!(
            compose("a", &[&"é".repeat(requests::MAX_TEXT_BYTES)]),
            Err(Error::InvalidText)
        );
        let body = "x".repeat(requests::MAX_TEXT_BYTES - SEPARATOR.len() - 1);
        assert_eq!(
            compose("a", &[&body]).unwrap().len(),
            requests::MAX_TEXT_BYTES
        );
        assert_eq!(compose("aa", &[&body]), Err(Error::InvalidText));
    }
    #[test]
    fn batch_is_ordered_and_bounded_as_one_message() {
        let a = compose("Compare", &["first", "second"]).unwrap();
        assert_eq!(a, format!("Compare{SEPARATOR}first{SEPARATOR}second"));
        assert_ne!(a, compose("Compare", &["second", "first"]).unwrap());
        assert_eq!(compose("a", &[]), Err(Error::InvalidText));
        assert_eq!(
            compose("a", &["x"; MAX_ATTACHMENTS + 1]),
            Err(Error::InvalidText)
        );
        assert!(compose("a", &["x"; MAX_ATTACHMENTS]).is_ok());
        let half = "x".repeat(requests::MAX_TEXT_BYTES / 2);
        assert_eq!(compose("a", &[&half, &half]), Err(Error::InvalidText));
    }
}
