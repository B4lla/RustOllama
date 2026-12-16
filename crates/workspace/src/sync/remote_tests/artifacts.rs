//! Bounded result byte receiver, bound to one exact test dispatch.
//! Host authenticates every request, authorizes export and filters sensitive
//! output before sending. No process spawning, network, persistent CAS,
//! parser, redaction guarantee or result freshness assertion here.
pub mod durable;
use super::{Artifact, Error, Hash, MAX_OUTPUT, Report, Start};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

pub const MAX_CHUNK: usize = 64 * 1024;
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    Logs,
    Junit,
    Coverage,
}

fn digest(bytes: &[u8]) -> Hash {
    Sha256::digest(bytes).into()
}
fn references(report: &Report) -> [(Kind, Option<&Artifact>); 3] {
    [
        (Kind::Logs, report.logs.as_ref()),
        (Kind::Junit, report.junit.as_ref()),
        (Kind::Coverage, report.coverage.as_ref()),
    ]
}

/// An explicit empty stream is different from an absent stream. Exact
/// replay is idempotent; gaps and overlapping new data are rejected.
pub struct Receiver {
    start: Start,
    streams: BTreeMap<Kind, Vec<u8>>,
    total: u64,
}
impl Receiver {
    pub fn new(start: &Start, authorized: bool) -> Result<Self, Error> {
        if !authorized {
            return Err(Error::Scope);
        }
        Ok(Self {
            start: start.clone(),
            streams: BTreeMap::new(),
            total: 0,
        })
    }
    fn check(&self, start: &Start, authorized: bool) -> Result<(), Error> {
        if !authorized || start != &self.start {
            return Err(Error::Scope);
        }
        Ok(())
    }
    pub fn begin(&mut self, start: &Start, kind: Kind, authorized: bool) -> Result<(), Error> {
        self.check(start, authorized)?;
        self.streams.entry(kind).or_default();
        Ok(())
    }
    pub fn offset(&self, start: &Start, kind: Kind, authorized: bool) -> Result<u64, Error> {
        self.check(start, authorized)?;
        Ok(self.streams.get(&kind).ok_or(Error::State)?.len() as u64)
    }
    pub fn append(
        &mut self,
        start: &Start,
        kind: Kind,
        offset: u64,
        bytes: &[u8],
        chunk_hash: Hash,
        authorized: bool,
    ) -> Result<u64, Error> {
        self.check(start, authorized)?;
        if bytes.is_empty() || bytes.len() > MAX_CHUNK {
            return Err(Error::Limit);
        }
        if digest(bytes) != chunk_hash {
            return Err(Error::Evidence);
        }
        let stream = self.streams.get_mut(&kind).ok_or(Error::State)?;
        let received = stream.len() as u64;
        let end = offset
            .checked_add(bytes.len() as u64)
            .ok_or(Error::Overflow)?;
        if offset < received {
            if end > received || stream.get(offset as usize..end as usize) != Some(bytes) {
                return Err(Error::Conflict);
            }
            return Ok(received);
        }
        if offset != received {
            return Err(Error::Stale);
        }
        let total = self
            .total
            .checked_add(bytes.len() as u64)
            .ok_or(Error::Overflow)?;
        if total > MAX_OUTPUT {
            return Err(Error::Limit);
        }
        stream.extend_from_slice(bytes);
        self.total = total;
        Ok(end)
    }
    /// Reject missing, extra, corrupted or incorrectly sized streams.
    /// On failure no verified package can escape; retry requires a new
    /// authorized receiver (or an external durable checkpoint adapter).
    pub fn seal(self, report: &Report, authorized: bool) -> Result<Package, Error> {
        self.check(&report.start, authorized)?;
        let package = Package {
            start: self.start,
            streams: self.streams,
        };
        package.verify(report)?;
        Ok(package)
    }
}

/// Immutable verified in-memory result bytes. A known digest alone never
/// authorizes retrieval; the host checks the exact dispatch and permission.
/// No unbounded read, file path, HTML rendering or parsing of result data.
pub struct Package {
    start: Start,
    streams: BTreeMap<Kind, Vec<u8>>,
}
impl Package {
    pub(super) fn verify(&self, report: &Report) -> Result<(), Error> {
        if report.start != self.start {
            return Err(Error::Scope);
        }
        let mut total = 0u64;
        for (kind, reference) in references(report) {
            match (self.streams.get(&kind), reference) {
                (None, None) => {}
                (Some(bytes), Some(artifact)) => {
                    if artifact.bytes != bytes.len() as u64 || artifact.sha256 != digest(bytes) {
                        return Err(Error::Evidence);
                    }
                    total = total.checked_add(artifact.bytes).ok_or(Error::Overflow)?;
                }
                _ => return Err(Error::Evidence),
            }
        }
        if total > MAX_OUTPUT {
            return Err(Error::Limit);
        }
        Ok(())
    }
    pub fn read(
        &self,
        start: &Start,
        kind: Kind,
        offset: u64,
        length: usize,
        authorized: bool,
    ) -> Result<&[u8], Error> {
        if !authorized || start != &self.start {
            return Err(Error::Scope);
        }
        if length == 0 || length > MAX_CHUNK {
            return Err(Error::Limit);
        }
        let stream = self.streams.get(&kind).ok_or(Error::State)?;
        if offset > stream.len() as u64 {
            return Err(Error::Stale);
        }
        let offset = offset as usize;
        let end = offset
            .checked_add(length)
            .ok_or(Error::Overflow)?
            .min(stream.len());
        stream.get(offset..end).ok_or(Error::Stale)
    }
}
