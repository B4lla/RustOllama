//! Byte-exact bounded terminal history. No ANSI interpretation, decoding,
//! persistence or automatic logging. Independent readers use absolute cursors.
use std::collections::VecDeque;

pub const MAX_REPLAY_BYTES: usize = 1024 * 1024;
pub const MAX_PAGE_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReplayError {
    Limit,
    FutureCursor,
    Overflow,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReplayBounds {
    pub first: u64,
    pub next: u64,
    pub retained: usize,
}

/// Payload is untrusted terminal data, intentionally not Debug.
pub struct ReplayPage {
    pub requested: u64,
    pub first: u64,
    pub next: u64,
    pub available_through: u64,
    /// Number of bytes dropped before the requested cursor could be read.
    pub gap_bytes: u64,
    pub bytes: Vec<u8>,
}
pub struct ReplayBuffer {
    capacity: usize,
    bytes: VecDeque<u8>,
    next: u64,
}
impl ReplayBuffer {
    pub fn new(capacity: usize) -> Result<Self, ReplayError> {
        if capacity == 0 || capacity > MAX_REPLAY_BYTES {
            return Err(ReplayError::Limit);
        }
        Ok(Self {
            capacity,
            bytes: VecDeque::new(),
            next: 0,
        })
    }
    pub fn bounds(&self) -> ReplayBounds {
        ReplayBounds {
            first: self.next - self.bytes.len() as u64,
            next: self.next,
            retained: self.bytes.len(),
        }
    }
    /// Drop oldest bytes rather than blocking a child on a hidden terminal.
    /// No claim that discarded bytes have been persisted.
    pub fn append(&mut self, input: &[u8]) -> Result<(), ReplayError> {
        let n = u64::try_from(input.len()).map_err(|_| ReplayError::Overflow)?;
        let next = self.next.checked_add(n).ok_or(ReplayError::Overflow)?;
        if input.len() >= self.capacity {
            self.bytes.clear();
            self.bytes
                .extend(input[input.len() - self.capacity..].iter().copied());
        } else {
            let evict = self
                .bytes
                .len()
                .saturating_add(input.len())
                .saturating_sub(self.capacity);
            self.bytes.drain(..evict);
            self.bytes.extend(input.iter().copied());
        }
        self.next = next;
        Ok(())
    }
    /// Returns at most limit bytes. A stale cursor reports an explicit gap.
    /// Cursor is a byte offset, never a line, character or ANSI token.
    pub fn page(&self, cursor: u64, limit: usize) -> Result<ReplayPage, ReplayError> {
        if limit == 0 || limit > MAX_PAGE_BYTES {
            return Err(ReplayError::Limit);
        }
        let bounds = self.bounds();
        if cursor > bounds.next {
            return Err(ReplayError::FutureCursor);
        }
        let first = cursor.max(bounds.first);
        let offset = usize::try_from(first - bounds.first).map_err(|_| ReplayError::Overflow)?;
        let bytes: Vec<_> = self
            .bytes
            .iter()
            .skip(offset)
            .take(limit)
            .copied()
            .collect();
        Ok(ReplayPage {
            requested: cursor,
            first,
            next: first + bytes.len() as u64,
            available_through: bounds.next,
            gap_bytes: first - cursor,
            bytes,
        })
    }
    /// Clearing a local view cannot reset an absolute cursor or imply that
    /// earlier output was erased on disk, at another client, or in memory.
    pub fn clear_retained(&mut self) {
        self.bytes.clear();
    }
}
