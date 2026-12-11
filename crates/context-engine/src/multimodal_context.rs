//! Explicit local multimodal payload preparation and caption result handoff.
//! No backend selection, model execution, network access or automatic OCR.
//! The host supplies verified capabilities and revalidates read authority.
use crate::retrieval::{SourceRef, content_hash};
use crate::{Hash, Scope, document_attachments as d, image_attachments as im};
use sha2::{Digest, Sha256};
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Denied,
    Stale,
    Invalid,
    Capacity,
    Image(im::Error),
    Document(d::Error),
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Binding {
    pub model: Hash,
    pub projector: Hash,
    pub runtime: Hash,
    pub configuration: Hash,
}
impl Binding {
    fn valid(self) -> bool {
        [self.model, self.projector, self.runtime, self.configuration]
            .iter()
            .all(|h| *h != [0; 32])
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Capability {
    Unknown,
    Unsupported,
    VerifiedLocal(Binding),
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Purpose {
    Vision,
    Caption,
}
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub max_edge: u32,
    pub max_rgba_bytes: usize,
    pub allow_downscale: bool,
}
/// Local request payload, deliberately not Debug or serializable. RGBA8
/// format is explicit, never claim model-specific tensors or token counts.
pub struct Request {
    scope: Scope,
    revision: u64,
    source: SourceRef,
    binding: Binding,
    purpose: Purpose,
    width: u32,
    height: u32,
    rgba: Vec<u8>,
    fingerprint: Hash,
    downscaled: bool,
}
fn field(h: &mut Sha256, b: &[u8]) {
    h.update((b.len() as u64).to_le_bytes());
    h.update(b);
}
impl Request {
    pub fn prepare(
        image: &im::DecodedImage,
        grant: &im::ImageGrant<'_>,
        capability: Capability,
        selected: Binding,
        purpose: Purpose,
        limits: Limits,
    ) -> Result<Self, Error> {
        let metadata = image.metadata(grant).map_err(Error::Image)?;
        if !selected.valid() {
            return Err(Error::Invalid);
        }
        match capability {
            Capability::VerifiedLocal(b) if b == selected => {}
            Capability::VerifiedLocal(_) => return Err(Error::Stale),
            _ => return Err(Error::Denied),
        }
        if !(1..=2048).contains(&limits.max_edge)
            || limits.max_rgba_bytes == 0
            || limits.max_rgba_bytes > 16 * 1024 * 1024
        {
            return Err(Error::Capacity);
        }
        let longest = metadata.width.max(metadata.height);
        if longest > limits.max_edge && !limits.allow_downscale {
            return Err(Error::Denied);
        }
        let edge = longest.min(limits.max_edge);
        let width =
            (u64::from(metadata.width) * u64::from(edge) / u64::from(longest)).max(1) as u32;
        let height =
            (u64::from(metadata.height) * u64::from(edge) / u64::from(longest)).max(1) as u32;
        let expected = (width as usize)
            .checked_mul(height as usize)
            .and_then(|n| n.checked_mul(4))
            .ok_or(Error::Capacity)?;
        if expected > limits.max_rgba_bytes {
            return Err(Error::Capacity);
        }
        let thumb = image
            .thumbnail(
                grant,
                im::ThumbnailRequest {
                    max_edge: limits.max_edge,
                    allow_downscale: limits.allow_downscale,
                },
            )
            .map_err(Error::Image)?;
        if thumb.dimensions() != (width, height) || thumb.rgba().len() != expected {
            return Err(Error::Invalid);
        }
        let rgba = thumb.rgba().to_vec();
        let mut h = Sha256::new();
        h.update(b"f09-local-vision-rgba8-v1");
        for id in [
            grant.scope.owner.as_str(),
            grant.scope.workspace.as_str(),
            grant.scope.project.as_ref().map_or("", |p| p.as_str()),
            grant.scope.conversation.as_str(),
        ] {
            field(&mut h, id.as_bytes());
        }
        h.update(grant.revision.to_le_bytes());
        field(&mut h, metadata.source.label.as_str().as_bytes());
        h.update(metadata.source.hash);
        for id in [
            selected.model,
            selected.projector,
            selected.runtime,
            selected.configuration,
        ] {
            h.update(id);
        }
        h.update([match purpose {
            Purpose::Vision => 1,
            Purpose::Caption => 2,
        }]);
        h.update(width.to_le_bytes());
        h.update(height.to_le_bytes());
        h.update(content_hash(&rgba));
        Ok(Self {
            scope: grant.scope.clone(),
            revision: grant.revision,
            source: metadata.source.clone(),
            binding: selected,
            purpose,
            width,
            height,
            rgba,
            fingerprint: h.finalize().into(),
            downscaled: longest > edge,
        })
    }
    fn check(&self, grant: &im::ImageGrant<'_>, selected: Binding) -> Result<(), Error> {
        if grant.scope != &self.scope || grant.admission != im::MediaAdmission::ApprovedLocalImage {
            return Err(Error::Denied);
        }
        if grant.revision != self.revision
            || grant.source != &self.source
            || selected != self.binding
        {
            return Err(Error::Stale);
        }
        Ok(())
    }
    pub fn fingerprint(&self) -> Hash {
        self.fingerprint
    }
    pub fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }
    pub fn downscaled(&self) -> bool {
        self.downscaled
    }
    pub fn purpose(&self) -> Purpose {
        self.purpose
    }
    /// Trusted local runtime only. Requires fresh read grant and exact
    /// effective model/configuration. No export consent follows from this.
    pub fn pixels(&self, grant: &im::ImageGrant<'_>, selected: Binding) -> Result<&[u8], Error> {
        self.check(grant, selected)?;
        Ok(&self.rgba)
    }
    /// Receipt from an authenticated local producer (not from model text).
    /// Caption is a generated description, not OCR or verified image facts.
    pub fn import_caption(
        &self,
        grant: &im::ImageGrant<'_>,
        selected: Binding,
        doc: &mut d::Document,
        document_grant: &d::Grant<'_>,
        receipt: CaptionReceipt<'_>,
        mut still_current: impl FnMut() -> bool,
    ) -> Result<d::Derivative, Error> {
        self.check(grant, selected)?;
        if self.purpose != Purpose::Caption
            || receipt.request != self.fingerprint
            || receipt.binding != self.binding
        {
            return Err(Error::Stale);
        }
        if doc.media() != d::Media::Image
            || doc.revision() != self.revision
            || doc.scope(document_grant).map_err(Error::Document)? != &self.scope
            || doc.source(document_grant).map_err(Error::Document)? != &self.source
        {
            return Err(Error::Stale);
        }
        if !still_current() {
            return Err(Error::Stale);
        }
        if receipt.text.is_empty()
            || receipt.text.len() > doc.limits().page_bytes
            || content_hash(receipt.text) != receipt.output_hash
        {
            return Err(Error::Invalid);
        }
        let mut h = Sha256::new();
        h.update(b"f09-local-caption-v1");
        h.update(self.fingerprint);
        h.update(self.binding.model);
        h.update(self.binding.projector);
        h.update(self.binding.runtime);
        h.update(self.binding.configuration);
        let extractor = d::Extractor {
            executable_hash: self.binding.runtime,
            configuration_hash: h.finalize().into(),
            method: d::Method::Caption,
        };
        doc.import(
            document_grant,
            d::Location::Image,
            extractor,
            self.source.hash,
            receipt.text,
        )
        .cloned()
        .map_err(Error::Document)
    }
}
/// Host attestation, not proof by itself that a real model produced output.
pub struct CaptionReceipt<'a> {
    pub request: Hash,
    pub binding: Binding,
    pub output_hash: Hash,
    pub text: &'a [u8],
}
