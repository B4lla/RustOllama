//! F09 local-only streaming text ingest, with explicit derivative identity.
//! No filesystem discovery, execution, network, authorization issuance or
//! tokenizer. All streams are supplied by a trusted host.
use crate::retrieval::{self, Admission, Index, Label, SourceRef, content_hash};
use crate::{Hash, Scope};
use sha2::{Digest, Sha256};
use std::io::{BufReader, Read};

pub const CONTRACT_VERSION: u16 = 1;
const MAX_INPUT: usize = 32 * 1024 * 1024;
const MAX_OUTPUT: usize = 32 * 1024 * 1024;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Denied,
    Stale,
    Invalid,
    Capacity,
    Encoding,
    Unsupported,
    Io,
    Cancelled,
    Index(retrieval::Error),
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Encoding {
    Utf8,
    Utf8Bom,
    Utf16Le,
    Utf16Be,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Text,
    Code,
    Log,
}
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub input_bytes: usize,
    pub output_bytes: usize,
}
impl Limits {
    fn validate(self) -> Result<(), Error> {
        if !(1..=MAX_INPUT).contains(&self.input_bytes)
            || !(1..=MAX_OUTPUT).contains(&self.output_bytes)
        {
            return Err(Error::Invalid);
        }
        Ok(())
    }
}
/// Extension allowlist is conservative; not a full MIME detector. Only
/// validated Unicode plain text is accepted, never parsed as executable content.
fn kind(label: &Label) -> Result<Kind, Error> {
    let name = label
        .as_str()
        .rsplit('/')
        .next()
        .ok_or(Error::Unsupported)?;
    let lower = name.to_ascii_lowercase();
    let ext = lower.rsplit_once('.').map(|(_, e)| e).unwrap_or("");
    match ext {
        "txt" | "md" | "rst" | "csv" | "tsv" => Ok(Kind::Text),
        "log" => Ok(Kind::Log),
        "rs" | "py" | "js" | "jsx" | "ts" | "tsx" | "c" | "h" | "cpp" | "hpp" | "java" | "go"
        | "sql" | "json" | "toml" | "yaml" | "yml" | "xml" | "html" | "css" | "sh" | "ps1"
        | "bat" | "cmd" | "rb" | "php" => Ok(Kind::Code),
        _ if matches!(
            lower.as_str(),
            "readme" | "license" | "makefile" | "dockerfile"
        ) =>
        {
            Ok(Kind::Text)
        }
        _ => Err(Error::Unsupported),
    }
}
pub struct Grant<'a> {
    pub scope: &'a Scope,
    pub revision: u64,
    pub original: &'a SourceRef,
    pub admission: Admission,
}
fn authorize(
    g: &Grant<'_>,
    scope: &Scope,
    revision: u64,
    original: &SourceRef,
) -> Result<(), Error> {
    if g.scope != scope || g.admission != Admission::ApprovedLocalText {
        return Err(Error::Denied);
    }
    if g.revision != revision || g.original != original {
        return Err(Error::Stale);
    }
    Ok(())
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lineage {
    pub original: SourceRef,
    /// Exact UTF-8 derivative bytes, not original file offsets.
    pub derivative: SourceRef,
    pub encoding: Encoding,
    pub kind: Kind,
    pub input_bytes: usize,
    pub output_bytes: usize,
}
pub struct TextAttachment {
    scope: Scope,
    revision: u64,
    lineage: Lineage,
    text: String,
}
impl TextAttachment {
    pub fn lineage(&self, g: &Grant<'_>) -> Result<&Lineage, Error> {
        authorize(g, &self.scope, self.revision, &self.lineage.original)?;
        Ok(&self.lineage)
    }
    /// Full exact decoded UTF-8 bytes, under explicit cap and live grant.
    pub fn verified_text(&self, g: &Grant<'_>, max_bytes: usize) -> Result<&str, Error> {
        self.lineage(g)?;
        if max_bytes == 0 || max_bytes > MAX_OUTPUT {
            return Err(Error::Invalid);
        }
        if self.text.len() > max_bytes {
            return Err(Error::Capacity);
        }
        Ok(&self.text)
    }
    /// Index only after the host revalidates the original grant. The caller
    /// must keep the original->derivative mapping and revoke/remove on changes.
    /// index_revision is independent of the external workspace revision.
    pub fn index(
        &self,
        g: &Grant<'_>,
        index: &mut Index,
        index_revision: u64,
    ) -> Result<SourceRef, Error> {
        self.lineage(g)?;
        index
            .upsert(
                &self.scope,
                index_revision,
                self.lineage.derivative.label.clone(),
                Admission::ApprovedLocalText,
                self.text.as_bytes(),
            )
            .map_err(Error::Index)
    }
    /// Explicit opt-in split of oversized UTF-8 lines, retaining exact ranges.
    pub fn index_fragmented(
        &self,
        g: &Grant<'_>,
        index: &mut Index,
        index_revision: u64,
    ) -> Result<SourceRef, Error> {
        self.lineage(g)?;
        index
            .upsert_with_chunking(
                &self.scope,
                index_revision,
                self.lineage.derivative.label.clone(),
                Admission::ApprovedLocalText,
                self.text.as_bytes(),
                retrieval::Chunking::SplitLongLines,
            )
            .map_err(Error::Index)
    }
    /// Preview whole physical LF-delimited lines. No implicit truncation,
    /// normalization of CRLF, or original-byte-range claim for converted text.
    pub fn preview(
        &self,
        g: &Grant<'_>,
        first: usize,
        last: usize,
        max_bytes: usize,
    ) -> Result<&str, Error> {
        self.lineage(g)?;
        if first == 0 || last < first || max_bytes == 0 || max_bytes > MAX_OUTPUT {
            return Err(Error::Invalid);
        }
        let mut start = None;
        let mut pos = 0usize;
        for (i, line) in self.text.split_inclusive('\n').enumerate() {
            if i + 1 == first {
                start = Some(pos);
            }
            pos += line.len();
            if let Some(begin) = start {
                if pos - begin > max_bytes {
                    return Err(Error::Capacity);
                }
                if i + 1 == last {
                    return self.text.get(begin..pos).ok_or(Error::Invalid);
                }
            }
        }
        Err(Error::Invalid)
    }
}
// Reject known binary signatures even when renamed. No claim that arbitrary
// polyglots or secrets can be recognized by this prefix inspection.
fn known_binary(prefix: &[u8]) -> bool {
    [
        b"%PDF-".as_slice(),
        b"PK\x03\x04",
        b"PK\x05\x06",
        b"PK\x07\x08",
        b"\x89PNG",
        b"\xff\xd8\xff",
        b"GIF87a",
        b"GIF89a",
        b"\x7fELF",
        b"MZ",
        b"\xd0\xcf\x11\xe0",
        b"\x00\x00\xfe\xff",
        b"\xff\xfe\x00\x00",
    ]
    .iter()
    .any(|magic| prefix.starts_with(magic))
        || (prefix.starts_with(b"RIFF") && prefix.get(8..12) == Some(b"WEBP"))
}
fn push(text: &mut String, c: char, limit: usize) -> Result<(), Error> {
    if c.is_control() && !matches!(c, '\r' | '\n' | '\t') {
        return Err(Error::Encoding);
    }
    if c.len_utf8() > limit - text.len() {
        return Err(Error::Capacity);
    }
    text.push(c);
    Ok(())
}
struct Bounded<R> {
    reader: R,
    hasher: Sha256,
    count: usize,
    limit: usize,
}
impl<R: Read> Bounded<R> {
    fn next(&mut self) -> Result<Option<u8>, Error> {
        let mut b = [0; 1];
        loop {
            match self.reader.read(&mut b) {
                Ok(0) => return Ok(None),
                Ok(1) => {
                    if self.count == self.limit {
                        return Err(Error::Capacity);
                    }
                    self.count += 1;
                    self.hasher.update(b);
                    return Ok(Some(b[0]));
                }
                Ok(_) => return Err(Error::Io),
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => return Err(Error::Io),
            }
        }
    }
}
fn utf8_next(
    first: u8,
    mut next: impl FnMut() -> Result<Option<u8>, Error>,
) -> Result<char, Error> {
    let len = match first {
        0..=0x7f => 1,
        0xc2..=0xdf => 2,
        0xe0..=0xef => 3,
        0xf0..=0xf4 => 4,
        _ => return Err(Error::Encoding),
    };
    let mut b = [0; 4];
    b[0] = first;
    for byte in &mut b[1..len] {
        *byte = next()?.ok_or(Error::Encoding)?;
    }
    std::str::from_utf8(&b[..len])
        .map_err(|_| Error::Encoding)?
        .chars()
        .next()
        .ok_or(Error::Encoding)
}
fn unit(
    first: u8,
    mut next: impl FnMut() -> Result<Option<u8>, Error>,
    le: bool,
) -> Result<u16, Error> {
    let bytes = [first, next()?.ok_or(Error::Encoding)?];
    Ok(if le {
        u16::from_le_bytes(bytes)
    } else {
        u16::from_be_bytes(bytes)
    })
}
/// Read buffered input once, hash the exact original bytes, decode incrementally
/// and cap the derivative independently. UTF-16 requires a BOM. No lossy
/// replacement or heuristic encoding guesses. Cancellation is cooperative,
/// not an I/O deadline; the caller must bound the underlying reader.
pub fn ingest<R: Read>(
    scope: &Scope,
    revision: u64,
    original: &SourceRef,
    g: &Grant<'_>,
    reader: R,
    limits: Limits,
    mut cancelled: impl FnMut() -> bool,
) -> Result<TextAttachment, Error> {
    authorize(g, scope, revision, original)?;
    limits.validate()?;
    let kind = kind(&original.label)?;
    if cancelled() {
        return Err(Error::Cancelled);
    }
    let mut input = Bounded {
        reader: BufReader::with_capacity(8192, reader),
        hasher: Sha256::new(),
        count: 0,
        limit: limits.input_bytes,
    };
    let mut prefix = Vec::with_capacity(12);
    while prefix.len() < 12 {
        match input.next()? {
            Some(b) => prefix.push(b),
            None => break,
        }
    }
    if known_binary(&prefix) {
        return Err(Error::Unsupported);
    }
    let (encoding, skip) = if prefix.starts_with(&[0xef, 0xbb, 0xbf]) {
        (Encoding::Utf8Bom, 3)
    } else if prefix.starts_with(&[0xff, 0xfe]) {
        (Encoding::Utf16Le, 2)
    } else if prefix.starts_with(&[0xfe, 0xff]) {
        (Encoding::Utf16Be, 2)
    } else {
        (Encoding::Utf8, 0)
    };
    let mut head = prefix[skip..].iter().copied();
    let mut next = || match head.next() {
        Some(b) => Ok(Some(b)),
        None => input.next(),
    };
    let mut text = String::new();
    let mut chars = 0usize;
    loop {
        if chars % 1024 == 0 && cancelled() {
            return Err(Error::Cancelled);
        }
        let Some(first) = next()? else {
            break;
        };
        let c = match encoding {
            Encoding::Utf8 | Encoding::Utf8Bom => utf8_next(first, &mut next)?,
            Encoding::Utf16Le | Encoding::Utf16Be => {
                let le = encoding == Encoding::Utf16Le;
                let u = unit(first, &mut next, le)?;
                if (0xd800..=0xdbff).contains(&u) {
                    let lo_first = next()?.ok_or(Error::Encoding)?;
                    let lo = unit(lo_first, &mut next, le)?;
                    if !(0xdc00..=0xdfff).contains(&lo) {
                        return Err(Error::Encoding);
                    }
                    char::from_u32(
                        0x10000 + ((u32::from(u) - 0xd800) << 10) + u32::from(lo) - 0xdc00,
                    )
                    .ok_or(Error::Encoding)?
                } else {
                    char::from_u32(u32::from(u)).ok_or(Error::Encoding)?
                }
            }
        };
        push(&mut text, c, limits.output_bytes)?;
        chars += 1;
    }
    if cancelled() {
        return Err(Error::Cancelled);
    }
    let actual: Hash = input.hasher.finalize().into();
    if actual != original.hash {
        return Err(Error::Stale);
    }
    let derivative = SourceRef {
        label: original.label.clone(),
        hash: content_hash(text.as_bytes()),
    };
    let lineage = Lineage {
        original: original.clone(),
        derivative,
        encoding,
        kind,
        input_bytes: input.count,
        output_bytes: text.len(),
    };
    Ok(TextAttachment {
        scope: scope.clone(),
        revision,
        lineage,
        text,
    })
}
