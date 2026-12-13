//! Bounded incremental JSONL framing for future supervised adapters.
//! This is not a vendor schema decoder or an RPC implementation.
//! Raw bytes are sensitive/untrusted; never log them.
pub const MAX_FRAME_BYTES: usize = 256 * 1024;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Limit,
    Utf8,
    Empty,
    Invalid,
    Truncated,
    Poisoned,
    Closed,
    Consumer,
}

pub struct Decoder {
    limit: usize,
    pending: Vec<u8>,
    failed: bool,
    closed: bool,
}
impl Decoder {
    pub fn new(limit: usize) -> Result<Self, Error> {
        if limit == 0 || limit > MAX_FRAME_BYTES {
            return Err(Error::Limit);
        }
        Ok(Self {
            limit,
            pending: Vec::new(),
            failed: false,
            closed: false,
        })
    }
    pub fn pending_bytes(&self) -> usize {
        self.pending.len()
    }
    fn fail(&mut self, error: Error) -> Error {
        self.pending.clear();
        self.failed = true;
        error
    }
    /// Delivery is synchronous and borrowed. Consumer must be fast, check
    /// schema/correlation independently, and never retry a partial batch.
    /// On any failure, poison the connection; no resynchronizing/replay.
    pub fn push(
        &mut self,
        chunk: &[u8],
        mut consume: impl FnMut(&str) -> Result<(), Error>,
    ) -> Result<usize, Error> {
        if self.failed {
            return Err(Error::Poisoned);
        }
        if self.closed {
            return Err(Error::Closed);
        }
        let mut frames = 0_usize;
        for part in chunk.split_inclusive(|b| *b == b'\n') {
            let end = part.last() == Some(&b'\n');
            let bytes = if end { &part[..part.len() - 1] } else { part };
            if self
                .pending
                .len()
                .checked_add(bytes.len())
                .is_none_or(|n| n > self.limit)
            {
                return Err(self.fail(Error::Limit));
            }
            self.pending.extend_from_slice(bytes);
            if !end {
                continue;
            }
            let line = self.pending.strip_suffix(b"\r").unwrap_or(&self.pending);
            let text = match std::str::from_utf8(line) {
                Ok(s) => s,
                Err(_) => return Err(self.fail(Error::Utf8)),
            };
            if text.trim().is_empty() {
                return Err(self.fail(Error::Empty));
            }
            if text.contains('\0') || text.contains('\r') {
                return Err(self.fail(Error::Invalid));
            }
            // Only object-shaped frames; strict JSON, duplicate keys and
            // vendor field validation belong to the downstream schema reader.
            if !text.trim_start().starts_with('{') || !text.trim_end().ends_with('}') {
                return Err(self.fail(Error::Invalid));
            }
            if consume(text).is_err() {
                return Err(self.fail(Error::Consumer));
            }
            self.pending.clear();
            frames = frames
                .checked_add(1)
                .ok_or_else(|| self.fail(Error::Limit))?;
        }
        Ok(frames)
    }
    /// EOF with incomplete bytes is an unknown transport outcome, never a
    /// terminal success or a complete JSON frame without newline.
    pub fn finish(&mut self) -> Result<(), Error> {
        if self.failed {
            return Err(Error::Poisoned);
        }
        if self.closed {
            return Err(Error::Closed);
        }
        if !self.pending.is_empty() {
            return Err(self.fail(Error::Truncated));
        }
        self.closed = true;
        Ok(())
    }
}
