//! F09 opt-in local image laboratory. No filesystem, provider or IPC effects.
//! Only a trusted host can supply current scope/revision/read grants. Hashes
//! bind bytes, not identity. Decoder limits are not an OS sandbox.
use crate::retrieval::{SourceRef, content_hash};
use crate::{Hash, Scope};
use image::{DynamicImage, GenericImageView, ImageFormat, ImageReader, RgbaImage};
use std::io::Cursor;

pub const CONTRACT_VERSION: u16 = 1;
pub const DEFAULT_BYTES: usize = 32 * 1024 * 1024;
pub const DEFAULT_PIXELS: u64 = 40_000_000;
const MAX_BYTES: usize = 64 * 1024 * 1024;
const MAX_PIXELS: u64 = 80_000_000;
const MAX_EDGE: u32 = 32768;
const MAX_ALLOC: u64 = 1024 * 1024 * 1024;
const MAX_THUMB_EDGE: u32 = 2048;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    InvalidLimits,
    Denied,
    Stale,
    TooLarge,
    UnsupportedFormat,
    FormatMismatch,
    Malformed,
    Animated,
    Decode,
    InvalidThumbnail,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub encoded_bytes: usize,
    pub pixels: u64,
    pub edge: u32,
    /// Best effort in codec; hard bound on explicit pixel estimates only.
    pub decoder_alloc: u64,
}
impl Limits {
    pub fn validate(self) -> Result<(), Error> {
        if !(1..=MAX_BYTES).contains(&self.encoded_bytes)
            || !(1..=MAX_PIXELS).contains(&self.pixels)
            || !(1..=MAX_EDGE).contains(&self.edge)
            || !(1..=MAX_ALLOC).contains(&self.decoder_alloc)
        {
            return Err(Error::InvalidLimits);
        }
        Ok(())
    }
    fn check_dimensions(self, w: u32, h: u32) -> Result<(), Error> {
        let pixels = u64::from(w) * u64::from(h);
        // 16-bit RGBA worst-case storage, not a bound on codec scratch/RSS.
        if w == 0
            || h == 0
            || w > self.edge
            || h > self.edge
            || pixels > self.pixels
            || pixels.checked_mul(8).is_none_or(|n| n > self.decoder_alloc)
        {
            return Err(Error::TooLarge);
        }
        Ok(())
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Png,
    Jpeg,
    Webp,
}
impl Format {
    fn codec(self) -> ImageFormat {
        match self {
            Self::Png => ImageFormat::Png,
            Self::Jpeg => ImageFormat::Jpeg,
            Self::Webp => ImageFormat::WebP,
        }
    }
    pub fn mime(self) -> &'static str {
        match self {
            Self::Png => "image/png",
            Self::Jpeg => "image/jpeg",
            Self::Webp => "image/webp",
        }
    }
    fn from_label(label: &str) -> Result<Self, Error> {
        let name = label.rsplit('/').next().ok_or(Error::UnsupportedFormat)?;
        let (_, ext) = name.rsplit_once('.').ok_or(Error::UnsupportedFormat)?;
        if ext.eq_ignore_ascii_case("png") {
            Ok(Self::Png)
        } else if ext.eq_ignore_ascii_case("jpg") || ext.eq_ignore_ascii_case("jpeg") {
            Ok(Self::Jpeg)
        } else if ext.eq_ignore_ascii_case("webp") {
            Ok(Self::Webp)
        } else {
            Err(Error::UnsupportedFormat)
        }
    }
}
/// Host-created exact read authority, checked again at every use. This
/// laboratory does not issue/authenticate or persist grants.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaAdmission {
    ApprovedLocalImage,
    Unknown,
    Ignored,
    Sensitive,
    Revoked,
}
pub struct ImageGrant<'a> {
    pub scope: &'a Scope,
    pub revision: u64,
    pub source: &'a SourceRef,
    pub admission: MediaAdmission,
}
fn authorize(
    grant: &ImageGrant<'_>,
    scope: &Scope,
    revision: u64,
    source: &SourceRef,
) -> Result<(), Error> {
    if grant.scope != scope || grant.admission != MediaAdmission::ApprovedLocalImage {
        return Err(Error::Denied);
    }
    if grant.revision != revision || grant.source != source {
        return Err(Error::Stale);
    }
    Ok(())
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Metadata {
    pub source: SourceRef,
    pub format: Format,
    pub width: u32,
    pub height: u32,
    pub encoded_bytes: usize,
}
/// No Debug or raw encoded payload in metadata. Pixels live only in memory.
pub struct DecodedImage {
    scope: Scope,
    revision: u64,
    metadata: Metadata,
    pixels: DynamicImage,
}
fn u32_at(bytes: &[u8], offset: usize, little: bool) -> Result<u32, Error> {
    let end = offset.checked_add(4).ok_or(Error::Malformed)?;
    let v: [u8; 4] = bytes
        .get(offset..end)
        .ok_or(Error::Malformed)?
        .try_into()
        .map_err(|_| Error::Malformed)?;
    Ok(if little {
        u32::from_le_bytes(v)
    } else {
        u32::from_be_bytes(v)
    })
}
/// Reject animated containers rather than quietly taking frame one. The codec
/// still validates compressed image data; this is not a malware scanner.
fn static_container(format: Format, bytes: &[u8]) -> Result<(), Error> {
    match format {
        Format::Png => {
            let mut pos = 8usize;
            let mut first = true;
            while pos < bytes.len() {
                let n =
                    usize::try_from(u32_at(bytes, pos, false)?).map_err(|_| Error::Malformed)?;
                let start = pos.checked_add(8).ok_or(Error::Malformed)?;
                let kind = bytes.get(pos + 4..start).ok_or(Error::Malformed)?;
                let end = start
                    .checked_add(n)
                    .and_then(|v| v.checked_add(4))
                    .ok_or(Error::Malformed)?;
                if end > bytes.len() || (first && (kind != b"IHDR" || n != 13)) {
                    return Err(Error::Malformed);
                }
                first = false;
                if kind == b"acTL" || kind == b"fcTL" || kind == b"fdAT" {
                    return Err(Error::Animated);
                }
                if kind == b"IEND" {
                    return if n == 0 && end == bytes.len() {
                        Ok(())
                    } else {
                        Err(Error::Malformed)
                    };
                }
                pos = end;
            }
            Err(Error::Malformed)
        }
        Format::Webp => {
            let declared =
                usize::try_from(u32_at(bytes, 4, true)?).map_err(|_| Error::Malformed)?;
            if declared.checked_add(8) != Some(bytes.len()) {
                return Err(Error::Malformed);
            }
            let mut pos = 12usize;
            let mut image = false;
            while pos < bytes.len() {
                let start = pos.checked_add(8).ok_or(Error::Malformed)?;
                let kind = bytes.get(pos..pos + 4).ok_or(Error::Malformed)?;
                let n =
                    usize::try_from(u32_at(bytes, pos + 4, true)?).map_err(|_| Error::Malformed)?;
                let end = start
                    .checked_add(n)
                    .and_then(|v| v.checked_add(n % 2))
                    .ok_or(Error::Malformed)?;
                if end > bytes.len() {
                    return Err(Error::Malformed);
                }
                if kind == b"ANIM" || kind == b"ANMF" {
                    return Err(Error::Animated);
                }
                if kind == b"VP8X" {
                    if n != 10 {
                        return Err(Error::Malformed);
                    }
                    if bytes[start] & 0x02 != 0 {
                        return Err(Error::Animated);
                    }
                }
                if kind == b"VP8 " || kind == b"VP8L" {
                    if image {
                        return Err(Error::Malformed);
                    }
                    image = true;
                }
                pos = end;
            }
            if image && pos == bytes.len() {
                Ok(())
            } else {
                Err(Error::Malformed)
            }
        }
        Format::Jpeg => {
            // Conservative standalone JPEG, not MPO or appended payload.
            if bytes.ends_with(&[0xff, 0xd9]) {
                Ok(())
            } else {
                Err(Error::Malformed)
            }
        }
    }
}
fn reader(bytes: &[u8], format: Format, limits: Limits) -> ImageReader<Cursor<&[u8]>> {
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format.codec());
    let mut codec_limits = image::Limits::default();
    codec_limits.max_image_width = Some(limits.edge);
    codec_limits.max_image_height = Some(limits.edge);
    codec_limits.max_alloc = Some(limits.decoder_alloc);
    reader.limits(codec_limits);
    reader
}
/// Called only on demand with the exact selected bytes, not on discovery.
pub fn decode(
    scope: &Scope,
    revision: u64,
    source: &SourceRef,
    grant: &ImageGrant<'_>,
    bytes: &[u8],
    limits: Limits,
) -> Result<DecodedImage, Error> {
    authorize(grant, scope, revision, source)?;
    limits.validate()?;
    if bytes.is_empty() || bytes.len() > limits.encoded_bytes {
        return Err(Error::TooLarge);
    }
    if content_hash(bytes) != source.hash {
        return Err(Error::Stale);
    }
    let format = Format::from_label(source.label.as_str())?;
    if image::guess_format(bytes).map_err(|_| Error::UnsupportedFormat)? != format.codec() {
        return Err(Error::FormatMismatch);
    }
    static_container(format, bytes)?;
    let (width, height) = reader(bytes, format, limits)
        .into_dimensions()
        .map_err(|_| Error::Decode)?;
    limits.check_dimensions(width, height)?;
    let pixels = reader(bytes, format, limits)
        .decode()
        .map_err(|_| Error::Decode)?;
    if pixels.dimensions() != (width, height) {
        return Err(Error::Malformed);
    }
    Ok(DecodedImage {
        scope: scope.clone(),
        revision,
        metadata: Metadata {
            source: source.clone(),
            format,
            width,
            height,
            encoded_bytes: bytes.len(),
        },
        pixels,
    })
}
/// Explicit, local thumbnail request. Separate from any model downscaling or
/// export consent. No original EXIF/ICC/filename embedded in this raw buffer.
pub struct ThumbnailRequest {
    pub max_edge: u32,
    pub allow_downscale: bool,
}
pub struct Thumbnail {
    pixels: RgbaImage,
}
impl Thumbnail {
    pub fn dimensions(&self) -> (u32, u32) {
        self.pixels.dimensions()
    }
    pub fn rgba(&self) -> &[u8] {
        self.pixels.as_raw()
    }
}
impl DecodedImage {
    pub fn metadata(&self, grant: &ImageGrant<'_>) -> Result<&Metadata, Error> {
        authorize(grant, &self.scope, self.revision, &self.metadata.source)?;
        Ok(&self.metadata)
    }
    /// Explicit sanitized candidate for an external review, not an export grant.
    /// Original container bytes/metadata are never copied. The exact pixels
    /// are re-encoded as PNG and the byte limit is checked before review.
    pub fn png_candidate(
        &self,
        grant: &ImageGrant<'_>,
        request: ThumbnailRequest,
        max_bytes: usize,
    ) -> Result<PngCandidate, Error> {
        use image::ImageEncoder;
        if !(1..=128 * 1024).contains(&max_bytes) || request.max_edge > 512 {
            return Err(Error::InvalidLimits);
        }
        let thumb = self.thumbnail(grant, request)?;
        let (width, height) = thumb.dimensions();
        let mut bytes = Vec::new();
        image::codecs::png::PngEncoder::new(&mut bytes)
            .write_image(thumb.rgba(), width, height, image::ExtendedColorType::Rgba8)
            .map_err(|_| Error::Decode)?;
        if bytes.is_empty() || bytes.len() > max_bytes {
            return Err(Error::TooLarge);
        }
        Ok(PngCandidate {
            scope: self.scope.clone(),
            revision: self.revision,
            source: self.metadata.source.clone(),
            width,
            height,
            hash: content_hash(&bytes),
            bytes,
        })
    }
    pub fn thumbnail(
        &self,
        grant: &ImageGrant<'_>,
        request: ThumbnailRequest,
    ) -> Result<Thumbnail, Error> {
        self.metadata(grant)?;
        if !(1..=MAX_THUMB_EDGE).contains(&request.max_edge) {
            return Err(Error::InvalidThumbnail);
        }
        let (w, h) = self.pixels.dimensions();
        let longest = w.max(h);
        if longest > request.max_edge && !request.allow_downscale {
            return Err(Error::Denied);
        }
        let edge = request.max_edge.min(longest);
        let width = ((u64::from(w) * u64::from(edge)) / u64::from(longest)).max(1) as u32;
        let height = ((u64::from(h) * u64::from(edge)) / u64::from(longest)).max(1) as u32;
        Ok(Thumbnail {
            pixels: image::imageops::thumbnail(&self.pixels, width, height),
        })
    }
}
/// In-memory derivative, without original metadata or raw source bytes.
/// The original exact grant is required even for accessing preview bytes.
pub struct PngCandidate {
    scope: Scope,
    revision: u64,
    source: SourceRef,
    width: u32,
    height: u32,
    hash: Hash,
    bytes: Vec<u8>,
}
impl PngCandidate {
    pub fn source(&self) -> &SourceRef {
        &self.source
    }
    pub fn revision(&self) -> u64 {
        self.revision
    }
    pub fn scope(&self) -> &Scope {
        &self.scope
    }
    pub fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }
    pub fn hash(&self) -> Hash {
        self.hash
    }
    pub fn preview(&self, grant: &ImageGrant<'_>) -> Result<&[u8], Error> {
        authorize(grant, &self.scope, self.revision, &self.source)?;
        Ok(&self.bytes)
    }
}
/// Reported/unknown is deliberately not equivalent to verified vision.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Vision {
    VerifiedLocal { model: Hash, projector: Hash },
    Unsupported,
    Unknown,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Route {
    LocalVisionCandidate,
    OfferExplicitTextExtraction,
    Unavailable,
}
/// No pixels, OCR, or external transfer are performed by this routing step.
/// A trusted host supplies verification for the exact effective model/projector.
pub fn route(
    image: &DecodedImage,
    grant: &ImageGrant<'_>,
    capability: Vision,
    selected_model: Hash,
    selected_projector: Option<Hash>,
    extractor_available: bool,
) -> Result<Route, Error> {
    image.metadata(grant)?;
    match capability {
        Vision::VerifiedLocal { model, projector }
            if model != [0; 32]
                && projector != [0; 32]
                && model == selected_model
                && Some(projector) == selected_projector =>
        {
            Ok(Route::LocalVisionCandidate)
        }
        Vision::VerifiedLocal { .. } => Err(Error::Stale),
        Vision::Unsupported | Vision::Unknown => Ok(if extractor_available {
            Route::OfferExplicitTextExtraction
        } else {
            Route::Unavailable
        }),
    }
}
