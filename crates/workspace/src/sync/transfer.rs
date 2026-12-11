//! Bounded binary ingress for one pending mirror stage and blob.
//! The trusted transport adapter authenticates the peer before calling.
//! This is not a CAS, durable resume journal or publication receipt.
pub mod checkpoint;
pub mod ingress;
use super::{Error, Hash, Mirror, Stage, valid};
use sha2::{Digest, Sha256};

pub const MAX_CHUNK: usize = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cursor {
    pub received: u64,
    pub total: u64,
    pub complete: bool,
}

pub struct Receiver {
    stage: Stage,
    hash: Hash,
    total: u64,
    bytes: Vec<u8>,
    complete: bool,
}

impl Receiver {
    pub fn begin(
        mirror: &mut Mirror,
        now: u64,
        stage: Stage,
        hash: Hash,
    ) -> Result<Self, Error> {
        mirror.advance(now)?;
        let total = mirror
            .missing(&stage)?
            .into_iter()
            .find_map(|(h, n)| (h == hash).then_some(n))
            .ok_or(Error::Scope)?;
        if !valid(hash) || total > crate::MAX_FILE as u64 {
            return Err(Error::Limit);
        }
        let empty: Hash = Sha256::digest([]).into();
        if total == 0 && hash != empty {
            return Err(Error::Evidence);
        }
        Ok(Self {
            stage,
            hash,
            total,
            bytes: Vec::new(),
            complete: total == 0,
        })
    }

    fn check(&self, mirror: &mut Mirror, now: u64, stage: &Stage) -> Result<(), Error> {
        mirror.advance(now)?;
        if stage != &self.stage {
            return Err(Error::Scope);
        }
        if !mirror.missing(stage)?.contains(&(self.hash, self.total)) {
            return Err(Error::Stale);
        }
        Ok(())
    }

    /// Reconnect within the same in-process stage: return the authoritative
    /// offset. Callers must never advance on a sender's claimed offset.
    pub fn resume(
        &self,
        mirror: &mut Mirror,
        now: u64,
        stage: &Stage,
    ) -> Result<Cursor, Error> {
        self.check(mirror, now, stage)?;
        Ok(Cursor {
            received: self.bytes.len() as u64,
            total: self.total,
            complete: self.complete,
        })
    }

    /// Exact offset, per-chunk digest and final full-blob digest.
    /// A replay of already received identical bytes is idempotent.
    /// A corrupt final blob resets the cursor; no bytes can escape as verified.
    pub fn receive(
        &mut self,
        mirror: &mut Mirror,
        now: u64,
        stage: &Stage,
        offset: u64,
        chunk: &[u8],
        chunk_hash: Hash,
    ) -> Result<Cursor, Error> {
        self.check(mirror, now, stage)?;
        if chunk.is_empty() || chunk.len() > MAX_CHUNK {
            return Err(Error::Limit);
        }
        let actual: Hash = Sha256::digest(chunk).into();
        if actual != chunk_hash {
            return Err(Error::Evidence);
        }
        let end = offset.checked_add(chunk.len() as u64).ok_or(Error::Overflow)?;
        if end > self.total {
            return Err(Error::Limit);
        }
        let received = self.bytes.len() as u64;
        if offset < received {
            if end > received
                || self.bytes.get(offset as usize..end as usize) != Some(chunk)
            {
                return Err(Error::Conflict);
            }
            return self.resume(mirror, now, stage);
        }
        if offset != received || self.complete {
            return Err(Error::Stale);
        }
        self.bytes.extend_from_slice(chunk);
        if end == self.total {
            let actual: Hash = Sha256::digest(&self.bytes).into();
            if actual != self.hash {
                self.bytes.clear();
                return Err(Error::Evidence);
            }
            self.complete = true;
        }
        self.resume(mirror, now, stage)
    }

    /// Consume only after all bytes verify and the stage remains live.
    /// The caller still has to write, pin and verify the scoped CAS before
    /// issuing a BlobReceipt; this operation alone cannot publish the head.
    pub fn finish(
        self,
        mirror: &mut Mirror,
        now: u64,
        stage: &Stage,
    ) -> Result<Vec<u8>, Error> {
        self.check(mirror, now, stage)?;
        if !self.complete {
            return Err(Error::State);
        }
        Ok(self.bytes)
    }
}
