//! Manual, opt-in Poppler adapter for trusted local laboratory fixtures only.
//! ai-terminal is NOT a sandbox. No automatic download, arbitrary argv,
//! password bypass, network use or extraction of untrusted documents.
use crate::document_attachments::{
    Derivative, Document, Error as DocumentError, Extractor, Grant, Location, Media, Method,
};
use crate::retrieval::{SourceRef, content_hash};
use crate::{Hash, Scope};
use ai_terminal::{Outcome, PreparedCommand, execute_trusted};
use ai_tool_broker::{Authorized, Request, Scope as ToolScope};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    future::Future,
    io::Read,
    path::{Path, PathBuf},
};

const MAX_PDF_BYTES: usize = 32 * 1024 * 1024;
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
    Document(DocumentError),
}
/// Explicitly trusted fixture only, NOT a flag that makes untrusted data safe.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputTrust {
    OperatorReviewedFixture,
    Untrusted,
}
pub struct Plan {
    scope: Scope,
    revision: u64,
    source: SourceRef,
    page: u32,
    path: PathBuf,
    max_input: usize,
    max_output: usize,
    extractor: Extractor,
    command: PreparedCommand,
}
fn verified(path: &Path, expected: Hash, max: usize) -> Result<(), Error> {
    if !path.is_absolute() || max == 0 || max > MAX_PDF_BYTES {
        return Err(Error::Invalid);
    }
    let metadata = fs::symlink_metadata(path).map_err(|_| Error::Io)?;
    if !metadata.is_file() || metadata.file_type().is_symlink() || metadata.len() > max as u64 {
        return Err(Error::Invalid);
    }
    let mut file = File::open(path).map_err(|_| Error::Io)?;
    let mut data = Vec::new();
    (&mut file)
        .take(max as u64 + 1)
        .read_to_end(&mut data)
        .map_err(|_| Error::Io)?;
    if data.len() > max {
        return Err(Error::Capacity);
    }
    if !data.starts_with(b"%PDF-") {
        return Err(Error::Invalid);
    }
    if content_hash(&data) != expected {
        return Err(Error::Stale);
    }
    Ok(())
}
impl Plan {
    /// Exact command and output budget for one requested physical page.
    /// Caller supplies a trusted private staging directory and pinned executable.
    /// The staged filename is bound to the original hash and is not user input.
    pub fn prepare(
        document: &Document,
        grant: &Grant<'_>,
        page: u32,
        trust: InputTrust,
        executable: &Path,
        executable_hash: Hash,
        staging: &Path,
        timeout_ms: u64,
        output_bytes: usize,
    ) -> Result<Self, Error> {
        if trust != InputTrust::OperatorReviewedFixture {
            return Err(Error::Denied);
        }
        let source = document.source(grant).map_err(Error::Document)?.clone();
        let scope = document.scope(grant).map_err(Error::Document)?.clone();
        let limits = document.limits();
        if document.media() != Media::Pdf
            || page == 0
            || page > limits.pages
            || executable_hash == [0; 32]
            || output_bytes == 0
            || output_bytes > limits.page_bytes
            || output_bytes > ai_terminal::MAX_OUTPUT
        {
            return Err(Error::Invalid);
        }
        if !staging.is_absolute()
            || fs::symlink_metadata(staging)
                .map_err(|_| Error::Io)?
                .file_type()
                .is_symlink()
        {
            return Err(Error::Invalid);
        }
        let staging = fs::canonicalize(staging).map_err(|_| Error::Io)?;
        let hex = source
            .hash
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<Vec<_>>()
            .join("");
        let path = staging.join(format!("{hex}.pdf"));
        verified(&path, source.hash, limits.original_bytes)?;
        let input = path.to_str().ok_or(Error::Invalid)?;
        let argv = vec![
            "-f".into(),
            page.to_string(),
            "-l".into(),
            page.to_string(),
            "-enc".into(),
            "UTF-8".into(),
            "-eol".into(),
            "unix".into(),
            "-nopgbrk".into(),
            input.into(),
            "-".into(),
        ];
        let tool_scope = ToolScope {
            owner: scope.owner.clone(),
            workspace: scope.workspace.clone(),
            project: scope.project.clone(),
            conversation: Some(scope.conversation.clone()),
        };
        let command = PreparedCommand::new(
            tool_scope,
            executable,
            &staging,
            argv,
            executable_hash,
            ai_terminal::Limits {
                timeout_ms,
                output_bytes,
            },
        )
        .map_err(|_| Error::Prepare)?;
        let mut h = Sha256::new();
        h.update(b"ai-pdf-page/poppler/v1;UTF-8;unix;nopgbrk");
        h.update(page.to_le_bytes());
        h.update(command.request().fingerprint);
        let extractor = Extractor {
            executable_hash,
            configuration_hash: h.finalize().into(),
            method: Method::PdfText,
        };
        Ok(Self {
            scope,
            revision: document.revision(),
            source,
            page,
            path,
            max_input: limits.original_bytes,
            max_output: output_bytes,
            extractor,
            command,
        })
    }
    /// Review and authorize this exact request via existing Tool Broker.
    pub fn request(&self) -> &Request {
        self.command.request()
    }
    /// Separate process, not isolated from host OS. Pre/post hash checks are
    /// not atomic with the child opening the path; trusted fixture only.
    /// Caller must revalidate real grants, stop on revocation and supply cancel.
    pub async fn execute<C: Future<Output = ()>>(
        self,
        document: &mut Document,
        grant: &Grant<'_>,
        authorized: Authorized,
        cancel: C,
    ) -> Result<Derivative, Error> {
        let source = document.source(grant).map_err(Error::Document)?;
        if source != &self.source
            || document.scope(grant).map_err(Error::Document)? != &self.scope
            || document.revision() != self.revision
        {
            return Err(Error::Stale);
        }
        verified(&self.path, self.source.hash, self.max_input)?;
        let result = execute_trusted(self.command, authorized, cancel)
            .await
            .map_err(|_| Error::Execution)?;
        if result.outcome == Outcome::Cancelled {
            return Err(Error::Cancelled);
        }
        if result.outcome != Outcome::Exited
            || !result.success
            || !result.direct_child_reaped
            || result.stdout.len() > self.max_output
            || !result.stderr.is_empty()
        {
            return Err(Error::Failed);
        }
        verified(&self.path, self.source.hash, self.max_input)?;
        // Output is only the requested page, not proof of total page count.
        // No OCR fallback or empty-page interpretation is fabricated.
        document
            .import(
                grant,
                Location::Page(self.page),
                self.extractor,
                self.source.hash,
                &result.stdout,
            )
            .cloned()
            .map_err(Error::Document)
    }
}
