//! F09 explicit local document derivatives. No extraction at discovery time.
//! Source and derivative hashes bind bytes, not identity or authorization.
use crate::retrieval::{self, Admission, Chunking, Index, Label, SourceRef, content_hash};
use crate::{Hash, Scope};
use std::collections::BTreeMap;

pub const CONTRACT_VERSION: u16 = 1;
const MAX_DOCUMENT_BYTES: usize = 32 * 1024 * 1024;
const MAX_TEXT_BYTES: usize = 16 * 1024 * 1024;
const MAX_PAGES: u32 = 4096;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Denied,
    Stale,
    Invalid,
    Capacity,
    Unsupported,
    Encoding,
    Duplicate,
    Missing,
    Index(retrieval::Error),
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Media {
    Pdf,
    Image,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdmissionState {
    ApprovedLocal,
    Unknown,
    Ignored,
    Sensitive,
    Revoked,
}
pub struct Grant<'a> {
    pub scope: &'a Scope,
    pub revision: u64,
    pub source: &'a SourceRef,
    pub admission: AdmissionState,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    PdfText,
    Ocr,
    Caption,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Location {
    Page(u32),
    Image,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Extractor {
    pub executable_hash: Hash,
    pub configuration_hash: Hash,
    pub method: Method,
}
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub original_bytes: usize,
    pub page_bytes: usize,
    pub aggregate_bytes: usize,
    pub pages: u32,
}
impl Limits {
    fn valid(self) -> bool {
        (1..=MAX_DOCUMENT_BYTES).contains(&self.original_bytes)
            && (1..=MAX_TEXT_BYTES).contains(&self.aggregate_bytes)
            && (1..=self.aggregate_bytes).contains(&self.page_bytes)
            && (1..=MAX_PAGES).contains(&self.pages)
    }
}
pub struct Document {
    scope: Scope,
    revision: u64,
    source: SourceRef,
    media: Media,
    limits: Limits,
    bytes: usize,
    parts: BTreeMap<Location, Part>,
}
struct Part {
    metadata: Derivative,
    text: String,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Derivative {
    pub original: SourceRef,
    pub location: Location,
    pub extractor: Extractor,
    pub reference: SourceRef,
    pub bytes: usize,
    /// An empty page is not evidence that the image contains no text.
    pub empty: bool,
}
fn authorize(
    scope: &Scope,
    revision: u64,
    source: &SourceRef,
    grant: &Grant<'_>,
) -> Result<(), Error> {
    if scope != grant.scope || grant.admission != AdmissionState::ApprovedLocal {
        return Err(Error::Denied);
    }
    if revision != grant.revision || source != grant.source {
        return Err(Error::Stale);
    }
    Ok(())
}
fn check_media(label: &Label, bytes: &[u8], media: Media) -> bool {
    let ext = label
        .as_str()
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase());
    match media {
        Media::Pdf => ext.as_deref() == Some("pdf") && bytes.starts_with(b"%PDF-"),
        Media::Image => match ext.as_deref() {
            Some("png") => bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
            Some("jpg" | "jpeg") => bytes.starts_with(b"\xff\xd8\xff"),
            Some("webp") => bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP"),
            _ => false,
        },
    }
}
impl Document {
    /// Explicit selection of already-authorized local bytes. Prefix validation
    /// does not establish a safe or structurally valid PDF/image.
    pub fn new(
        scope: &Scope,
        revision: u64,
        source: &SourceRef,
        grant: &Grant<'_>,
        media: Media,
        original: &[u8],
        limits: Limits,
    ) -> Result<Self, Error> {
        authorize(scope, revision, source, grant)?;
        if !limits.valid() {
            return Err(Error::Invalid);
        }
        if original.is_empty() || original.len() > limits.original_bytes {
            return Err(Error::Capacity);
        }
        if content_hash(original) != source.hash {
            return Err(Error::Stale);
        }
        if !check_media(&source.label, original, media) {
            return Err(Error::Unsupported);
        }
        Ok(Self {
            scope: scope.clone(),
            revision,
            source: source.clone(),
            media,
            limits,
            bytes: 0,
            parts: BTreeMap::new(),
        })
    }
    pub fn source(&self, grant: &Grant<'_>) -> Result<&SourceRef, Error> {
        authorize(&self.scope, self.revision, &self.source, grant)?;
        Ok(&self.source)
    }
    pub fn scope(&self, grant: &Grant<'_>) -> Result<&Scope, Error> {
        self.source(grant)?;
        Ok(&self.scope)
    }
    pub fn revision(&self) -> u64 {
        self.revision
    }
    pub fn media(&self) -> Media {
        self.media
    }
    pub fn limits(&self) -> Limits {
        self.limits
    }
    fn check_location(&self, location: Location, method: Method) -> Result<(), Error> {
        match (self.media, location, method) {
            (Media::Pdf, Location::Page(n), Method::PdfText | Method::Ocr)
                if (1..=self.limits.pages).contains(&n) =>
            {
                Ok(())
            }
            (Media::Image, Location::Image, Method::Ocr | Method::Caption) => Ok(()),
            _ => Err(Error::Invalid),
        }
    }
    /// Import output from a trusted host/extractor, not model assertions.
    /// No replacement: a second extraction requires a new document session
    /// and revocation of the previous derivative grants by the host.
    pub fn import(
        &mut self,
        grant: &Grant<'_>,
        location: Location,
        extractor: Extractor,
        original_hash: Hash,
        output: &[u8],
    ) -> Result<&Derivative, Error> {
        self.source(grant)?;
        self.check_location(location, extractor.method)?;
        if original_hash != self.source.hash {
            return Err(Error::Stale);
        }
        if extractor.executable_hash == [0; 32] || extractor.configuration_hash == [0; 32] {
            return Err(Error::Invalid);
        }
        if self.parts.contains_key(&location) {
            return Err(Error::Duplicate);
        }
        if output.len() > self.limits.page_bytes
            || output.len() > self.limits.aggregate_bytes - self.bytes
        {
            return Err(Error::Capacity);
        }
        let text = std::str::from_utf8(output).map_err(|_| Error::Encoding)?;
        if text
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
        {
            return Err(Error::Encoding);
        }
        let suffix = match location {
            Location::Page(n) => format!("page-{n}"),
            Location::Image => "image".into(),
        };
        // Namespace includes the original digest so unrelated documents
        // never share an index label just because their page text matches.
        let digest: String = self
            .source
            .hash
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<Vec<_>>()
            .join("");
        let label = Label::parse(&format!(
            "document/{}/{digest}/{suffix}",
            self.source.label.as_str()
        ))
        .map_err(Error::Index)?;
        let metadata = Derivative {
            original: self.source.clone(),
            location,
            extractor,
            reference: SourceRef {
                label,
                hash: content_hash(output),
            },
            bytes: output.len(),
            empty: text.trim().is_empty(),
        };
        self.parts.insert(
            location,
            Part {
                metadata,
                text: text.to_owned(),
            },
        );
        self.bytes += output.len();
        Ok(&self.parts.get(&location).ok_or(Error::Missing)?.metadata)
    }
    pub fn derivative(&self, grant: &Grant<'_>, location: Location) -> Result<&Derivative, Error> {
        self.source(grant)?;
        Ok(&self.parts.get(&location).ok_or(Error::Missing)?.metadata)
    }
    /// Exact page metadata and bounded text, without inventing original PDF offsets.
    pub fn preview(
        &self,
        grant: &Grant<'_>,
        location: Location,
        max_bytes: usize,
    ) -> Result<&str, Error> {
        self.source(grant)?;
        if max_bytes == 0 {
            return Err(Error::Invalid);
        }
        let part = self.parts.get(&location).ok_or(Error::Missing)?;
        if part.text.len() > max_bytes {
            return Err(Error::Capacity);
        }
        Ok(&part.text)
    }
    /// Metadata-only inventory for the trusted host to maintain original to
    /// derivative grant lineage. No payload and no automatic export.
    pub fn derivatives(&self, grant: &Grant<'_>) -> Result<Vec<Derivative>, Error> {
        self.source(grant)?;
        Ok(self.parts.values().map(|p| p.metadata.clone()).collect())
    }
    /// Invalidate all explicitly supplied, currently indexed derivatives of
    /// this document. Only the trusted host may invoke after revocation.
    /// The caller supplies the exact current external scope/source identity
    /// and inventory; this is not authenticated authority or disk deletion.
    pub fn invalidate_indexed(
        &self,
        scope: &Scope,
        original: &SourceRef,
        index: &mut Index,
        expected_index_revision: u64,
        indexed: &[SourceRef],
    ) -> Result<usize, Error> {
        if scope != &self.scope {
            return Err(Error::Denied);
        }
        if original != &self.source {
            return Err(Error::Stale);
        }
        if indexed
            .iter()
            .any(|r| !self.parts.values().any(|p| &p.metadata.reference == r))
        {
            return Err(Error::Stale);
        }
        index
            .invalidate_sources(scope, expected_index_revision, indexed)
            .map_err(Error::Index)
    }
    pub fn index_part(
        &self,
        grant: &Grant<'_>,
        location: Location,
        index: &mut Index,
        expected_revision: u64,
    ) -> Result<SourceRef, Error> {
        self.source(grant)?;
        let part = self.parts.get(&location).ok_or(Error::Missing)?;
        index
            .upsert_with_chunking(
                &self.scope,
                expected_revision,
                part.metadata.reference.label.clone(),
                Admission::ApprovedLocalText,
                part.text.as_bytes(),
                Chunking::SplitLongLines,
            )
            .map_err(Error::Index)
    }
}
