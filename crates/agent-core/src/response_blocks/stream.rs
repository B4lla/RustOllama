//! Single in-flight bounded frame; host serializes transport and time.
//! No incremental UI, no raw malformed model output.
use super::{Error, Evidence, Key, MAX_WIRE, Receipt, Store, id};
use crate::tools::digest;
pub struct Frame {
    key: Key,
    event: String,
    deadline_ms: u64,
    now: u64,
    next: u32,
    bytes: Vec<u8>,
    failed: Option<Error>,
}
impl Frame {
    pub fn new(key: Key, event: String, now: u64, deadline_ms: u64) -> Result<Self, Error> {
        if !id(&event) || deadline_ms <= now || deadline_ms - now > 60_000 {
            return Err(Error::Bounds);
        }
        Ok(Self {
            key,
            event,
            deadline_ms,
            now,
            next: 0,
            bytes: Vec::new(),
            failed: None,
        })
    }
    fn clock(&mut self, now: u64) -> Result<(), Error> {
        if now < self.now || now >= self.deadline_ms {
            self.failed.get_or_insert(Error::Stale);
            self.bytes.clear();
            return Err(Error::Stale);
        }
        self.now = now;
        Ok(())
    }
    pub fn push(&mut self, now: u64, sequence: u32, chunk: &[u8]) -> Result<(), Error> {
        self.clock(now)?;
        if let Some(e) = self.failed {
            return Err(e);
        }
        if sequence != self.next || self.next >= 1024 || chunk.is_empty() {
            self.failed = Some(Error::Conflict);
            self.bytes.clear();
            return Err(Error::Conflict);
        }
        if self
            .bytes
            .len()
            .checked_add(chunk.len())
            .is_none_or(|n| n > MAX_WIRE)
        {
            self.failed = Some(Error::Size);
            self.bytes.clear();
            return Err(Error::Size);
        }
        self.bytes.extend_from_slice(chunk);
        self.next += 1;
        Ok(())
    }
    pub fn finish(
        mut self,
        now: u64,
        store: &mut Store,
        catalog: &[Evidence],
    ) -> Result<Receipt, Error> {
        let _ = self.clock(now);
        if let Some(e) = self.failed {
            return store.reject_frame(
                self.key,
                &self.event,
                digest(format!("response-frame-rejected-v1:{e:?}").as_bytes()),
                e,
            );
        }
        match std::str::from_utf8(&self.bytes) {
            Ok(raw) => store.ingest(self.key, &self.event, raw, catalog, now),
            Err(_) => store.reject_frame(self.key, &self.event, digest(&self.bytes), Error::Schema),
        }
    }
    pub fn cancel(mut self, store: &mut Store) -> Result<Receipt, Error> {
        self.bytes.clear();
        store.reject_frame(
            self.key,
            &self.event,
            digest(b"response-frame-cancelled-v1"),
            Error::Stale,
        )
    }
}
