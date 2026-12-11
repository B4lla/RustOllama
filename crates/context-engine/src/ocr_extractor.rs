//! Manual local OCR and PDF rasterization, exclusively trusted fixtures.
//! The process runner is NOT an OS sandbox. No automatic staging, download,
//! model selection, shell, arbitrary arguments, or remote fallback.
use crate::pdf_extractor::InputTrust;
use crate::retrieval::{Label, SourceRef, content_hash};
use crate::{Hash, Scope, document_attachments as d, image_attachments as im};
use ai_terminal::{Outcome, PreparedCommand, execute_trusted};
use ai_tool_broker::{Authorized, Request, Scope as ToolScope};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    future::Future,
    io::Read,
    path::{Path, PathBuf},
};

const MAX_IMAGE: usize = 32 * 1024 * 1024;
const MAX_TRAINEDDATA: usize = 128 * 1024 * 1024;
const MAX_RENDER_EDGE: u32 = 2048;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Denied,
    Stale,
    Invalid,
    Capacity,
    Io,
    Prepare,
    Execution,
    Failed,
    Cancelled,
    Document(d::Error),
    Image(im::Error),
}
type Result<T> = std::result::Result<T, Error>;
fn hex(hash: Hash) -> String {
    hash.iter()
        .map(|b| format!("{b:02x}"))
        .collect::<Vec<_>>()
        .join("")
}
fn field(h: &mut Sha256, b: &[u8]) {
    h.update((b.len() as u64).to_le_bytes());
    h.update(b);
}
fn directory(path: &Path) -> Result<PathBuf> {
    if !path.is_absolute() {
        return Err(Error::Invalid);
    }
    for a in path.ancestors().filter(|p| !p.as_os_str().is_empty()) {
        let m = fs::symlink_metadata(a).map_err(|_| Error::Io)?;
        if !m.is_dir() || m.file_type().is_symlink() {
            return Err(Error::Invalid);
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            if m.file_attributes() & 0x400 != 0 {
                return Err(Error::Invalid);
            }
        }
    }
    let p = fs::canonicalize(path).map_err(|_| Error::Io)?;
    if p.parent().is_none() || p.to_str().is_none() {
        return Err(Error::Invalid);
    }
    Ok(p)
}
fn read_verified(path: &Path, expected: Hash, max: usize) -> Result<Vec<u8>> {
    if !path.is_absolute() || expected == [0; 32] || max == 0 || max > MAX_IMAGE {
        return Err(Error::Invalid);
    }
    let m = fs::symlink_metadata(path).map_err(|_| Error::Io)?;
    if !m.is_file() || m.file_type().is_symlink() {
        return Err(Error::Invalid);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if m.file_attributes() & 0x400 != 0 {
            return Err(Error::Invalid);
        }
    }
    if m.len() > max as u64 {
        return Err(Error::Capacity);
    }
    let mut bytes = Vec::new();
    File::open(path)
        .map_err(|_| Error::Io)?
        .take(max as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| Error::Io)?;
    if bytes.len() > max {
        return Err(Error::Capacity);
    }
    if content_hash(&bytes) != expected {
        return Err(Error::Stale);
    }
    Ok(bytes)
}
fn verify_model(path: &Path, expected: Hash) -> Result<()> {
    let m = fs::symlink_metadata(path).map_err(|_| Error::Io)?;
    if !m.is_file()
        || m.file_type().is_symlink()
        || m.len() == 0
        || m.len() > MAX_TRAINEDDATA as u64
    {
        return Err(Error::Invalid);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if m.file_attributes() & 0x400 != 0 {
            return Err(Error::Invalid);
        }
    }
    let mut file = File::open(path).map_err(|_| Error::Io)?;
    let mut h = Sha256::new();
    let mut buf = [0; 65536];
    let mut bytes = 0usize;
    loop {
        let n = file.read(&mut buf).map_err(|_| Error::Io)?;
        if n == 0 {
            break;
        }
        bytes = bytes.checked_add(n).ok_or(Error::Capacity)?;
        if bytes > MAX_TRAINEDDATA {
            return Err(Error::Capacity);
        }
        h.update(&buf[..n]);
    }
    let actual: Hash = h.finalize().into();
    if bytes == 0 || expected == [0; 32] || actual != expected {
        return Err(Error::Stale);
    }
    Ok(())
}
fn path_arg(path: &Path) -> Result<String> {
    path.to_str().map(str::to_owned).ok_or(Error::Invalid)
}
fn tool_scope(s: &Scope) -> ToolScope {
    ToolScope {
        owner: s.owner.clone(),
        workspace: s.workspace.clone(),
        project: s.project.clone(),
        conversation: Some(s.conversation.clone()),
    }
}
fn bind_document(
    doc: &d::Document,
    g: &d::Grant<'_>,
    scope: &Scope,
    revision: u64,
    original: &SourceRef,
) -> Result<()> {
    if doc.scope(g).map_err(Error::Document)? != scope
        || doc.source(g).map_err(Error::Document)? != original
        || doc.revision() != revision
    {
        return Err(Error::Stale);
    }
    Ok(())
}
fn unused(doc: &d::Document, g: &d::Grant<'_>, location: d::Location) -> Result<()> {
    match doc.derivative(g, location) {
        Ok(_) => Err(Error::Document(d::Error::Duplicate)),
        Err(d::Error::Missing) => Ok(()),
        Err(e) => Err(Error::Document(e)),
    }
}
fn verified_image(
    scope: &Scope,
    revision: u64,
    source: &SourceRef,
    bytes: &[u8],
    limits: im::Limits,
) -> Result<im::Metadata> {
    let g = im::ImageGrant {
        scope,
        revision,
        source,
        admission: im::MediaAdmission::ApprovedLocalImage,
    };
    let img = im::decode(scope, revision, source, &g, bytes, limits).map_err(Error::Image)?;
    img.metadata(&g).cloned().map_err(Error::Image)
}
pub struct Program<'a> {
    pub path: &'a Path,
    pub hash: Hash,
}
#[derive(Debug, Clone, Copy)]
pub struct ProcessLimits {
    pub timeout_ms: u64,
    pub output_bytes: usize,
}
pub struct RasterPlan {
    scope: Scope,
    revision: u64,
    original: SourceRef,
    page: u32,
    stage: PathBuf,
    path: PathBuf,
    max_input: usize,
    edge: u32,
    limits: im::Limits,
    renderer: Hash,
    configuration: Hash,
    command: PreparedCommand,
}
/// Produced only after an approved raster command succeeds. No Debug/raw
/// payload logging. Host may stage the PNG in its own protected CAS.
pub struct Raster {
    scope: Scope,
    revision: u64,
    original: SourceRef,
    page: u32,
    renderer: Hash,
    configuration: Hash,
    image: SourceRef,
    metadata: im::Metadata,
    png: Vec<u8>,
}
impl Raster {
    pub fn image(&self, doc: &d::Document, g: &d::Grant<'_>) -> Result<&SourceRef> {
        bind_document(doc, g, &self.scope, self.revision, &self.original)?;
        Ok(&self.image)
    }
    pub fn png(&self, doc: &d::Document, g: &d::Grant<'_>) -> Result<&[u8]> {
        self.image(doc, g)?;
        Ok(&self.png)
    }
    pub fn dimensions(&self, doc: &d::Document, g: &d::Grant<'_>) -> Result<(u32, u32)> {
        self.image(doc, g)?;
        Ok((self.metadata.width, self.metadata.height))
    }
}
impl RasterPlan {
    /// One physical page to stdout, no output file opened by this adapter.
    pub fn prepare(
        doc: &d::Document,
        g: &d::Grant<'_>,
        page: u32,
        trust: InputTrust,
        program: Program<'_>,
        staging: &Path,
        edge: u32,
        limits: im::Limits,
        process: ProcessLimits,
    ) -> Result<Self> {
        if trust != InputTrust::OperatorReviewedFixture {
            return Err(Error::Denied);
        }
        let original = doc.source(g).map_err(Error::Document)?.clone();
        let scope = doc.scope(g).map_err(Error::Document)?.clone();
        if doc.media() != d::Media::Pdf
            || page == 0
            || page > doc.limits().pages
            || !(1..=MAX_RENDER_EDGE).contains(&edge)
            || edge > limits.edge
            || process.output_bytes == 0
            || process.output_bytes > limits.encoded_bytes
            || program.hash == [0; 32]
        {
            return Err(Error::Invalid);
        }
        limits.validate().map_err(Error::Image)?;
        let stage = directory(staging)?;
        let path = stage.join(format!("{}.pdf", hex(original.hash)));
        let bytes = read_verified(&path, original.hash, doc.limits().original_bytes)?;
        if !bytes.starts_with(b"%PDF-") {
            return Err(Error::Invalid);
        }
        let argv = vec![
            "-png".into(),
            "-singlefile".into(),
            "-f".into(),
            page.to_string(),
            "-l".into(),
            page.to_string(),
            "-scale-to".into(),
            edge.to_string(),
            path_arg(&path)?,
            "-".into(),
        ];
        let command = PreparedCommand::new(
            tool_scope(&scope),
            program.path,
            &stage,
            argv,
            program.hash,
            ai_terminal::Limits {
                timeout_ms: process.timeout_ms,
                output_bytes: process.output_bytes,
            },
        )
        .map_err(|_| Error::Prepare)?;
        let mut h = Sha256::new();
        h.update(b"f09-pdftocairo-v1");
        h.update(command.request().fingerprint);
        h.update(original.hash);
        Ok(Self {
            scope,
            revision: doc.revision(),
            original,
            page,
            stage,
            path,
            max_input: doc.limits().original_bytes,
            edge,
            limits,
            renderer: program.hash,
            configuration: h.finalize().into(),
            command,
        })
    }
    pub fn request(&self) -> &Request {
        self.command.request()
    }
    pub async fn execute<C: Future<Output = ()>>(
        self,
        doc: &d::Document,
        g: &d::Grant<'_>,
        authorized: Authorized,
        cancel: C,
        mut still_current: impl FnMut() -> bool,
    ) -> Result<Raster> {
        bind_document(doc, g, &self.scope, self.revision, &self.original)?;
        if !still_current() {
            return Err(Error::Stale);
        }
        if directory(&self.stage)? != self.stage {
            return Err(Error::Stale);
        }
        read_verified(&self.path, self.original.hash, self.max_input)?;
        let result = execute_trusted(self.command, authorized, cancel)
            .await
            .map_err(|_| Error::Execution)?;
        if result.outcome == Outcome::Cancelled {
            return Err(Error::Cancelled);
        }
        if result.outcome != Outcome::Exited
            || !result.success
            || !result.direct_child_reaped
            || !result.stderr.is_empty()
        {
            return Err(Error::Failed);
        }
        if !still_current() {
            return Err(Error::Stale);
        }
        read_verified(&self.path, self.original.hash, self.max_input)?;
        let digest = content_hash(&result.stdout);
        let label = Label::parse(&format!(
            "raster/{}/page-{}/{}.png",
            hex(self.original.hash),
            self.page,
            hex(digest)
        ))
        .map_err(|_| Error::Invalid)?;
        let image = SourceRef {
            label,
            hash: digest,
        };
        let metadata = verified_image(
            &self.scope,
            self.revision,
            &image,
            &result.stdout,
            self.limits,
        )?;
        if metadata.width.max(metadata.height) > self.edge {
            return Err(Error::Capacity);
        }
        Ok(Raster {
            scope: self.scope,
            revision: self.revision,
            original: self.original,
            page: self.page,
            renderer: self.renderer,
            configuration: self.configuration,
            image,
            metadata,
            png: result.stdout,
        })
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Language {
    English,
    Spanish,
}
impl Language {
    fn name(self) -> &'static str {
        match self {
            Self::English => "eng",
            Self::Spanish => "spa",
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Segmentation {
    Automatic,
    SingleBlock,
    SparseText,
}
impl Segmentation {
    fn arg(self) -> &'static str {
        match self {
            Self::Automatic => "3",
            Self::SingleBlock => "6",
            Self::SparseText => "11",
        }
    }
}
pub struct OcrOptions {
    pub language: Language,
    pub traineddata_hash: Hash,
    pub segmentation: Segmentation,
    pub process: ProcessLimits,
}
pub struct OcrPlan {
    scope: Scope,
    revision: u64,
    original: SourceRef,
    location: d::Location,
    stage: PathBuf,
    input: SourceRef,
    path: PathBuf,
    model_dir: PathBuf,
    model: PathBuf,
    model_hash: Hash,
    image_limits: im::Limits,
    max_output: usize,
    extractor: d::Extractor,
    command: PreparedCommand,
}
impl OcrPlan {
    /// Original image only, PNG/JPEG/WebP validated by image-lab. A backend
    /// that cannot decode the chosen format fails; no implicit converter.
    pub fn image(
        doc: &d::Document,
        g: &d::Grant<'_>,
        trust: InputTrust,
        program: Program<'_>,
        staging: &Path,
        limits: im::Limits,
        options: OcrOptions,
    ) -> Result<Self> {
        if trust != InputTrust::OperatorReviewedFixture {
            return Err(Error::Denied);
        }
        if doc.media() != d::Media::Image {
            return Err(Error::Invalid);
        }
        let source = doc.source(g).map_err(Error::Document)?.clone();
        let ext = source
            .label
            .as_str()
            .rsplit_once('.')
            .map(|(_, e)| e.to_ascii_lowercase())
            .ok_or(Error::Invalid)?;
        if !matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "webp") {
            return Err(Error::Invalid);
        }
        let stage = directory(staging)?;
        let path = stage.join(format!("{}.{}", hex(source.hash), ext));
        Self::prepare(
            doc,
            g,
            program,
            stage,
            path,
            source,
            d::Location::Image,
            limits,
            options,
            None,
        )
    }
    /// OCR a renderer receipt for exactly this PDF/page. The host must stage
    /// the returned PNG bytes at the documented digest-bound path first.
    pub fn page(
        doc: &d::Document,
        g: &d::Grant<'_>,
        raster: &Raster,
        trust: InputTrust,
        program: Program<'_>,
        staging: &Path,
        limits: im::Limits,
        options: OcrOptions,
    ) -> Result<Self> {
        if trust != InputTrust::OperatorReviewedFixture {
            return Err(Error::Denied);
        }
        if doc.media() != d::Media::Pdf {
            return Err(Error::Invalid);
        }
        let image = raster.image(doc, g)?.clone();
        let stage = directory(staging)?;
        let path = stage.join(format!(
            "{}-page-{}-{}.png",
            hex(raster.original.hash),
            raster.page,
            hex(image.hash)
        ));
        Self::prepare(
            doc,
            g,
            program,
            stage,
            path,
            image,
            d::Location::Page(raster.page),
            limits,
            options,
            Some((raster.renderer, raster.configuration)),
        )
    }
    fn prepare(
        doc: &d::Document,
        g: &d::Grant<'_>,
        program: Program<'_>,
        stage: PathBuf,
        path: PathBuf,
        input: SourceRef,
        location: d::Location,
        limits: im::Limits,
        options: OcrOptions,
        raster: Option<(Hash, Hash)>,
    ) -> Result<Self> {
        let original = doc.source(g).map_err(Error::Document)?.clone();
        let scope = doc.scope(g).map_err(Error::Document)?.clone();
        unused(doc, g, location)?;
        if options.traineddata_hash == [0; 32]
            || program.hash == [0; 32]
            || options.process.output_bytes == 0
            || options.process.output_bytes > doc.limits().page_bytes
        {
            return Err(Error::Invalid);
        }
        limits.validate().map_err(Error::Image)?;
        let bytes = read_verified(&path, input.hash, limits.encoded_bytes.min(MAX_IMAGE))?;
        verified_image(&scope, doc.revision(), &input, &bytes, limits)?;
        // The hash in the directory name makes the reviewed argv bind to
        // the intended traineddata. Actual contents are checked pre/post.
        let model_dir =
            directory(&stage.join(format!("tessdata-{}", hex(options.traineddata_hash))))?;
        let model = model_dir.join(format!("{}.traineddata", options.language.name()));
        verify_model(&model, options.traineddata_hash)?;
        let argv = vec![
            path_arg(&path)?,
            "stdout".into(),
            "--tessdata-dir".into(),
            path_arg(&model_dir)?,
            "-l".into(),
            options.language.name().into(),
            "--oem".into(),
            "1".into(),
            "--psm".into(),
            options.segmentation.arg().into(),
        ];
        let command = PreparedCommand::new(
            tool_scope(&scope),
            program.path,
            &stage,
            argv,
            program.hash,
            ai_terminal::Limits {
                timeout_ms: options.process.timeout_ms,
                output_bytes: options.process.output_bytes,
            },
        )
        .map_err(|_| Error::Prepare)?;
        let mut h = Sha256::new();
        h.update(b"f09-tesseract-v1;strip-single-final-formfeed");
        h.update(command.request().fingerprint);
        h.update(original.hash);
        h.update(input.hash);
        h.update(options.traineddata_hash);
        if let Some((renderer, configuration)) = raster {
            h.update([1]);
            h.update(renderer);
            h.update(configuration);
        } else {
            h.update([0]);
        }
        field(&mut h, options.language.name().as_bytes());
        field(&mut h, options.segmentation.arg().as_bytes());
        let extractor = d::Extractor {
            executable_hash: program.hash,
            configuration_hash: h.finalize().into(),
            method: d::Method::Ocr,
        };
        Ok(Self {
            scope,
            revision: doc.revision(),
            original,
            location,
            stage,
            input,
            path,
            model_dir,
            model,
            model_hash: options.traineddata_hash,
            image_limits: limits,
            max_output: options.process.output_bytes,
            extractor,
            command,
        })
    }
    pub fn request(&self) -> &Request {
        self.command.request()
    }
    pub async fn execute<C: Future<Output = ()>>(
        self,
        doc: &mut d::Document,
        g: &d::Grant<'_>,
        authorized: Authorized,
        cancel: C,
        mut still_current: impl FnMut() -> bool,
    ) -> Result<d::Derivative> {
        bind_document(doc, g, &self.scope, self.revision, &self.original)?;
        unused(doc, g, self.location)?;
        if !still_current() {
            return Err(Error::Stale);
        }
        if directory(&self.stage)? != self.stage || directory(&self.model_dir)? != self.model_dir {
            return Err(Error::Stale);
        }
        read_verified(
            &self.path,
            self.input.hash,
            self.image_limits.encoded_bytes.min(MAX_IMAGE),
        )?;
        verify_model(&self.model, self.model_hash)?;
        let result = execute_trusted(self.command, authorized, cancel)
            .await
            .map_err(|_| Error::Execution)?;
        if result.outcome == Outcome::Cancelled {
            return Err(Error::Cancelled);
        }
        // stderr may contain non-fatal OCR diagnostics; do not log it or
        // treat it as recognized text. Exit and bounded capture still apply.
        if result.outcome != Outcome::Exited
            || !result.success
            || !result.direct_child_reaped
            || result.stdout.len() > self.max_output
        {
            return Err(Error::Failed);
        }
        if !still_current() {
            return Err(Error::Stale);
        }
        read_verified(
            &self.path,
            self.input.hash,
            self.image_limits.encoded_bytes.min(MAX_IMAGE),
        )?;
        verify_model(&self.model, self.model_hash)?;
        let text = ocr_text(&result.stdout)?;
        if !still_current() {
            return Err(Error::Stale);
        }
        doc.import(g, self.location, self.extractor, self.original.hash, text)
            .cloned()
            .map_err(Error::Document)
    }
}
fn ocr_text(bytes: &[u8]) -> Result<&[u8]> {
    // One page only; strip a single terminal page separator if present.
    // Remaining controls are rejected by document import.
    let bytes = bytes.strip_suffix(&[0x0c]).unwrap_or(bytes);
    let text = std::str::from_utf8(bytes).map_err(|_| Error::Document(d::Error::Encoding))?;
    if text
        .chars()
        .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
    {
        return Err(Error::Document(d::Error::Encoding));
    }
    Ok(bytes)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn one_terminal_page_separator_only() {
        assert_eq!(ocr_text(b"hello\n\x0c"), Ok(b"hello\n".as_slice()));
        assert_eq!(
            ocr_text(b"hello\x0cworld"),
            Err(Error::Document(d::Error::Encoding))
        );
        assert_eq!(ocr_text(b"\xff"), Err(Error::Document(d::Error::Encoding)));
        assert_eq!(ocr_text(b"\x0c"), Ok(b"".as_slice()));
    }
}
