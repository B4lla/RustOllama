//! Transport-independent download admission and local staging. The caller
//! supplies an already-authorized response reader and observations; this
//! module performs no DNS, HTTP, redirects, auth, provider or runtime calls.
use super::{
    Error, Imported, Limits, Result, Store, digest, existing, regular, require_id, verify_file,
};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, OpenOptions},
    io::{Read, Write},
    path::PathBuf,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Source {
    HuggingFace,
    Ollama,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Spec {
    pub source: Source,
    /// Opaque non-secret immutable origin/revision identifier chosen by host.
    /// Not a URL or an authorization. Host must resolve official endpoints.
    pub origin: String,
    pub sha256: String,
    pub bytes: u64,
    /// Exact strong HTTP entity tag, non-secret. No weak tags or dates.
    pub etag: String,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StagingLimits {
    pub max_partial_bytes: u64,
    pub max_total_staging_bytes: u64,
    pub free_margin_bytes: u64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Review {
    pub download_confirmed: bool,
    pub license_reviewed: bool,
    pub source_verified: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Request {
    pub transfer_id: String,
    pub offset: u64,
    pub range: Option<String>,
    pub if_range: Option<String>,
    pub verify_only: bool,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Response {
    pub status: u16,
    pub etag: Option<String>,
    pub content_range: Option<String>,
    pub content_length: Option<u64>,
    pub identity_encoding: bool,
    /// Host must validate TLS, final origin and network policy independently.
    pub transport_verified: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    Receive { bytes: u64 },
    RestartRequired,
    VerifyComplete,
    RetryTransient,
    Reject,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Progress {
    Incomplete { offset: u64 },
    Complete { offset: u64 },
    Cancelled { offset: u64 },
}
pub const MAX_RETRIES: u32 = 3;

fn strong(s: &str) -> bool {
    let b = s.as_bytes();
    (2..=256).contains(&b.len())
        && b[0] == b'"'
        && b[b.len() - 1] == b'"'
        && b[1..b.len() - 1]
            .iter()
            .all(|v| *v == 0x21 || (0x23..=0x7e).contains(v))
}
impl Spec {
    pub fn validate(&self) -> Result<()> {
        require_id(&self.sha256)?;
        if self.bytes == 0
            || self.origin.is_empty()
            || self.origin.len() > 256
            || !self
                .origin
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_./:@".contains(&b))
            || self.origin.contains("://")
            || self.origin.contains('@')
            || !strong(&self.etag)
        {
            return Err(Error::Protocol);
        }
        Ok(())
    }
    pub fn id(&self) -> Result<String> {
        self.validate()?;
        Ok(digest(&serde_json::to_vec(&(
            "rust-ai-model-transfer-v1",
            self,
        ))?))
    }
    pub fn request(&self, offset: u64) -> Result<Request> {
        let id = self.id()?;
        if offset > self.bytes {
            return Err(Error::Integrity);
        }
        Ok(Request {
            transfer_id: id,
            offset,
            range: if offset > 0 && offset < self.bytes {
                Some(format!("bytes={offset}-"))
            } else {
                None
            },
            if_range: if offset > 0 && offset < self.bytes {
                Some(self.etag.clone())
            } else {
                None
            },
            verify_only: offset == self.bytes,
        })
    }
}
fn number(s: &str) -> Option<u64> {
    if s.is_empty() || s.len() > 20 || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}
fn range(s: &str) -> Option<(u64, u64, u64)> {
    let (interval, total) = s.strip_prefix("bytes ")?.split_once('/')?;
    let (start, end) = interval.split_once('-')?;
    let (a, b, t) = (number(start)?, number(end)?, number(total)?);
    if a > b || b >= t {
        return None;
    }
    Some((a, b, t))
}
pub fn decide(spec: &Spec, offset: u64, r: &Response) -> Result<Decision> {
    spec.validate()?;
    if offset > spec.bytes {
        return Err(Error::Integrity);
    }
    if !r.transport_verified {
        return Ok(Decision::Reject);
    }
    if matches!(r.status, 408 | 429 | 500 | 502 | 503 | 504) {
        return Ok(Decision::RetryTransient);
    }
    if !r.identity_encoding {
        return Ok(Decision::Reject);
    }
    // No implicit redirects, no weak/missing validator, no automatic reset.
    if r.etag.as_deref() != Some(spec.etag.as_str()) {
        return Ok(if matches!(r.status, 200 | 206 | 416) && offset > 0 {
            Decision::RestartRequired
        } else {
            Decision::Reject
        });
    }
    match r.status {
        200 if offset > 0 => Ok(Decision::RestartRequired),
        200 if r.content_range.is_none() && r.content_length == Some(spec.bytes) => {
            Ok(Decision::Receive { bytes: spec.bytes })
        }
        206 if offset > 0 && offset < spec.bytes => {
            match r.content_range.as_deref().and_then(range) {
                Some((start, end, total))
                    if start == offset
                        && total == spec.bytes
                        && r.content_length == Some(end - start + 1) =>
                {
                    Ok(Decision::Receive {
                        bytes: end - start + 1,
                    })
                }
                _ => Ok(Decision::RestartRequired),
            }
        }
        416 if offset == spec.bytes
            && r.content_range
                .as_deref()
                .and_then(|s| s.strip_prefix("bytes */"))
                .and_then(number)
                == Some(spec.bytes) =>
        {
            Ok(Decision::VerifyComplete)
        }
        416 if offset > 0 => Ok(Decision::RestartRequired),
        _ => Ok(Decision::Reject),
    }
}
/// Host supplies transient retry count and jitter; never retries integrity,
/// protocol or authorization errors automatically. Returned delay is a hint.
pub fn retry_delay(
    decision: Decision,
    already_retried: u32,
    base_ms: u64,
    jitter_ms: u64,
) -> Option<u64> {
    if decision != Decision::RetryTransient
        || already_retried >= MAX_RETRIES
        || base_ms == 0
        || jitter_ms > base_ms
    {
        return None;
    }
    base_ms
        .checked_mul(1_u64.checked_shl(already_retried)?)?
        .checked_add(jitter_ms)
}
fn admitted(r: Review) -> Result<()> {
    if !r.download_confirmed || !r.license_reviewed || !r.source_verified {
        return Err(Error::State);
    }
    Ok(())
}
impl Store {
    fn partial(&self, spec: &Spec) -> Result<PathBuf> {
        Ok(self
            .root
            .join("staging")
            .join(format!("download-{}.partial", spec.id()?)))
    }
    fn partial_len(&self, spec: &Spec) -> Result<u64> {
        let n = regular(&self.partial(spec)?)?.map_or(0, |m| m.len());
        if n > spec.bytes {
            return Err(Error::Integrity);
        }
        Ok(n)
    }
    fn reserve(&self, spec: &Spec, limits: StagingLimits, additional: u64) -> Result<()> {
        if limits.max_partial_bytes == 0
            || limits.max_total_staging_bytes == 0
            || spec.bytes > limits.max_partial_bytes
        {
            return Err(Error::Quota);
        }
        let mut total = 0_u64;
        let mut count = 0usize;
        for entry in fs::read_dir(self.root.join("staging"))? {
            count += 1;
            if count > super::catalog::MAX_INVENTORY {
                return Err(Error::Limit);
            }
            total = total
                .checked_add(existing(&entry?.path())?.len())
                .ok_or(Error::Limit)?;
        }
        if total.checked_add(additional).ok_or(Error::Limit)? > limits.max_total_staging_bytes {
            return Err(Error::Quota);
        }
        let required = additional
            .checked_add(limits.free_margin_bytes)
            .ok_or(Error::Limit)?;
        if fs2::available_space(&self.root)? < required {
            return Err(Error::Quota);
        }
        Ok(())
    }
    pub fn download_request(
        &self,
        spec: &Spec,
        review: Review,
        limits: StagingLimits,
    ) -> Result<Request> {
        admitted(review)?;
        let offset = self.partial_len(spec)?;
        self.reserve(spec, limits, spec.bytes - offset)?;
        spec.request(offset)
    }
    /// Stream a response previously admitted by the host. A short body or
    /// cancellation retains the received prefix for later retry; exact final
    /// SHA-256 is mandatory before publication. No network/client here.
    pub fn receive_download(
        &mut self,
        spec: &Spec,
        review: Review,
        limits: StagingLimits,
        exchange: (&Request, &Response),
        mut body: impl Read,
        mut progress: impl FnMut(u64) -> bool,
    ) -> Result<Progress> {
        let (request, response) = exchange;
        let current = self.download_request(spec, review, limits)?;
        if request != &current {
            return Err(Error::Stale);
        }
        if current.verify_only {
            return Err(Error::State);
        }
        let Decision::Receive { bytes } = decide(spec, current.offset, response)? else {
            return Err(Error::Protocol);
        };
        let path = self.partial(spec)?;
        if !progress(current.offset) {
            return Ok(Progress::Cancelled {
                offset: current.offset,
            });
        }
        let mut file = if current.offset == 0 && regular(&path)?.is_none() {
            let mut opts = OpenOptions::new();
            opts.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                opts.mode(0o600);
            }
            let file = opts.open(&path)?;
            #[cfg(unix)]
            if let Some(parent) = path.parent() {
                fs::File::open(parent)?.sync_all()?;
            }
            file
        } else {
            OpenOptions::new().append(true).open(&path)?
        };
        if file.metadata()?.len() != current.offset {
            return Err(Error::Stale);
        }
        let mut total = 0_u64;
        let mut buffer = [0; 64 * 1024];
        while total < bytes {
            let cap = usize::try_from((bytes - total).min(buffer.len() as u64))
                .map_err(|_| Error::Limit)?;
            let n = match body.read(&mut buffer[..cap]) {
                Ok(n) => n,
                Err(e) => {
                    file.sync_all()?;
                    return Err(e.into());
                }
            };
            if n == 0 {
                file.sync_all()?;
                return Ok(Progress::Incomplete {
                    offset: current.offset + total,
                });
            }
            file.write_all(&buffer[..n])?;
            total += n as u64;
            if total < bytes && !progress(current.offset + total) {
                file.sync_all()?;
                return Ok(Progress::Cancelled {
                    offset: current.offset + total,
                });
            }
        }
        // Reject bodies longer than the admitted range, rolling back just
        // this response. No truncation of older confirmed prefix.
        let mut extra = [0; 1];
        match body.read(&mut extra) {
            Ok(0) => {}
            Ok(_) => {
                file.set_len(current.offset)?;
                file.sync_all()?;
                return Err(Error::Protocol);
            }
            Err(e) => {
                file.set_len(current.offset)?;
                file.sync_all()?;
                return Err(e.into());
            }
        }
        file.sync_all()?;
        #[cfg(unix)]
        if let Some(parent) = path.parent() {
            fs::File::open(parent)?.sync_all()?;
        }
        let offset = current.offset + total;
        if !progress(offset) {
            return Ok(Progress::Cancelled { offset });
        }
        Ok(if offset == spec.bytes {
            Progress::Complete { offset }
        } else {
            Progress::Incomplete { offset }
        })
    }
    /// Fully rehash before publishing via existing no-clobber CAS. The
    /// original partial remains until explicit discard; no automatic deletion.
    /// Reserve a second full staging copy because import is not zero-copy.
    pub fn finalize_download(
        &mut self,
        spec: &Spec,
        review: Review,
        staging: StagingLimits,
        limits: Limits,
        progress: impl FnMut(u64) -> bool,
    ) -> Result<Imported> {
        admitted(review)?;
        if self.partial_len(spec)? != spec.bytes {
            return Err(Error::State);
        }
        self.reserve(spec, staging, spec.bytes)?;
        let p = self.partial(spec)?;
        verify_file(&p, spec.bytes, &spec.sha256)?;
        let label = format!("download-{:?}:{}", spec.source, spec.id()?);
        self.import_checked(
            &p,
            Some(&label),
            Some(&spec.sha256),
            Some(spec.bytes),
            limits,
            progress,
        )
    }
    /// Explicit discard of only the reviewed partial identity and length.
    /// Never removes committed model blobs, manifests or other transfers.
    pub fn discard_partial(
        &mut self,
        spec: &Spec,
        expected_offset: u64,
        confirmed: bool,
    ) -> Result<()> {
        if !confirmed {
            return Err(Error::State);
        }
        let p = self.partial(spec)?;
        if existing(&p)?.len() != expected_offset {
            return Err(Error::Stale);
        }
        fs::remove_file(p)?;
        #[cfg(unix)]
        fs::File::open(self.root.join("staging"))?.sync_all()?;
        Ok(())
    }
}
