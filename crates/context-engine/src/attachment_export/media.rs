//! Exact media preview for the Codex subscription route. No external
//! transfer until the pinned image wire schema is independently verified.
//! This is deliberately not a generic payload or authorization permit.
use super::{Destination, Error, verify_provider};
use crate::{
    Hash,
    attachment_lifecycle::{Lease, Registry},
    image_attachments::{ImageGrant, PngCandidate},
};
use ai_domain::Support;
use ai_provider_gateway as pg;
use pg::lifecycle::process::managed::TextRoute;
use sha2::{Digest, Sha256};

pub const MAX_IMAGES: usize = 4;
pub const MAX_TOTAL_BYTES: usize = 128 * 1024;
pub struct Image<'a> {
    pub candidate: &'a PngCandidate,
    pub grant: &'a ImageGrant<'a>,
    pub lease: &'a Lease,
}
/// Frozen local review, no API for extracting an approved external payload.
pub struct Preview {
    route: TextRoute,
    destination: Destination,
    fingerprint: Hash,
    expires_ms: u64,
}
impl Preview {
    pub fn fingerprint(&self) -> Hash {
        self.fingerprint
    }
    pub fn expires_ms(&self) -> u64 {
        self.expires_ms
    }
    pub fn transport_ready(&self) -> bool {
        false
    }
}
fn field(h: &mut Sha256, b: &[u8]) {
    h.update((b.len() as u64).to_le_bytes());
    h.update(b);
}
fn fingerprint(
    route: &TextRoute,
    destination: &Destination,
    prompt: &str,
    images: &[Image<'_>],
    registry: &Registry,
    nonce: Hash,
    now: u64,
) -> Result<Hash, Error> {
    if route.binding().selection().account.provider.as_str() != "codex"
        || route.binding().billing() != pg::Billing::Subscription
        || route.binding().selection().mode != pg::Mode::NativeAgent
        || route.binding().capabilities().image != Support::Supported
    {
        return Err(Error::Provider);
    }
    if nonce == [0; 32]
        || destination.endpoint == [0; 32]
        || destination.transport == [0; 32]
        || images.is_empty()
        || images.len() > MAX_IMAGES
    {
        return Err(Error::Invalid);
    }
    pg::codex::wire_v2::requests::validate_text(prompt).map_err(|_| Error::Invalid)?;
    let mut h = Sha256::new();
    h.update(b"rustollama/f09/codex-media-preview/v1");
    h.update(nonce);
    h.update(destination.endpoint);
    h.update(destination.transport);
    h.update(route.release());
    h.update(route.profile());
    h.update(route.segment().history);
    h.update(route.segment().workspace_revision);
    h.update(route.segment().policy_revision);
    h.update(route.segment().generation.to_le_bytes());
    h.update(route.lease().deadline_ms.to_le_bytes());
    for id in [
        route.native().as_str(),
        route.connection().as_str(),
        route.lease().run.as_str(),
        route.binding().revision().as_str(),
        route.binding().selection().model.as_str(),
        prompt,
    ] {
        field(&mut h, id.as_bytes());
    }
    h.update((images.len() as u64).to_le_bytes());
    let mut total = 0usize;
    for (i, item) in images.iter().enumerate() {
        let c = item.candidate;
        if images[..i]
            .iter()
            .any(|a| a.candidate.source() == c.source())
        {
            return Err(Error::Invalid);
        }
        verify_provider(
            c.scope(),
            route.binding(),
            route.account(),
            route.negotiated(),
            now,
        )?;
        registry
            .validate(c.scope(), item.lease)
            .map_err(|_| Error::Denied)?;
        if item.lease.source() != c.source() {
            return Err(Error::Stale);
        }
        let bytes = c.preview(item.grant).map_err(|_| Error::Denied)?;
        total = total.checked_add(bytes.len()).ok_or(Error::Capacity)?;
        if total > MAX_TOTAL_BYTES {
            return Err(Error::Capacity);
        }
        field(&mut h, c.source().label.as_str().as_bytes());
        h.update(c.source().hash);
        h.update(c.hash());
        h.update(c.revision().to_le_bytes());
        h.update(item.lease.epoch().to_le_bytes());
        let (w, hg) = c.dimensions();
        h.update(w.to_le_bytes());
        h.update(hg.to_le_bytes());
        field(&mut h, bytes);
    }
    Ok(h.finalize().into())
}
impl Preview {
    pub fn prepare(
        route: TextRoute,
        destination: Destination,
        prompt: &str,
        images: &[Image<'_>],
        registry: &Registry,
        nonce: Hash,
        now: u64,
        expires_ms: u64,
    ) -> Result<Self, Error> {
        if expires_ms <= now
            || expires_ms - now > 120_000
            || expires_ms > route.lease().deadline_ms
            || expires_ms > route.account().valid_until_ms
            || expires_ms > route.negotiated().valid_until_ms
        {
            return Err(Error::Expired);
        }
        let fingerprint = fingerprint(&route, &destination, prompt, images, registry, nonce, now)?;
        Ok(Self {
            route,
            destination,
            fingerprint,
            expires_ms,
        })
    }
    /// Revalidate exact preview only. Even a matching fingerprint does not
    /// authorize network or file transfer. Future wire adapter must consume
    /// a separate explicit F09 network approval after schema verification.
    pub fn recheck(
        &self,
        route: &TextRoute,
        destination: &Destination,
        prompt: &str,
        images: &[Image<'_>],
        registry: &Registry,
        nonce: Hash,
        now: u64,
    ) -> Result<(), Error> {
        if now >= self.expires_ms {
            return Err(Error::Expired);
        }
        if route != &self.route
            || destination != &self.destination
            || fingerprint(route, destination, prompt, images, registry, nonce, now)?
                != self.fingerprint
        {
            return Err(Error::Stale);
        }
        Ok(())
    }
}
