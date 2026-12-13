//! Trusted adapter boundary connecting verified transfer bytes and CAS receipts.
//! Implementations must enforce scope, quotas, durable bytes and pins.
use super::{Error, Hash, Mirror, Receiver, Stage, valid};
use crate::sync::BlobReceipt;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stored {
    pub evidence: Hash,
    pub durable_and_pinned: bool,
}
/// The actual CAS adapter belongs to the storage integration; no hash-only
/// authorization, no global lookup, no receipt before durable pin.
pub trait BlobSink {
    fn lookup_and_pin(
        &mut self,
        stage: &Stage,
        hash: Hash,
        bytes: u64,
    ) -> Result<Option<Stored>, Error>;
    fn store_and_pin(&mut self, stage: &Stage, hash: Hash, bytes: &[u8]) -> Result<Stored, Error>;
}
fn observe(
    mirror: &mut Mirror,
    now: u64,
    stage: &Stage,
    hash: Hash,
    bytes: u64,
    stored: Stored,
) -> Result<(), Error> {
    if !stored.durable_and_pinned || !valid(stored.evidence) {
        return Err(Error::Evidence);
    }
    mirror.observe_blob(
        now,
        BlobReceipt {
            stage: stage.clone(),
            sha256: hash,
            bytes,
            evidence: stored.evidence,
            scoped_verified: true,
        },
    )
}
/// Reuse verified scoped CAS hits; never mark an unverified hit as present.
/// On adapter/receipt failure, stop and reconcile possible physical effects.
pub fn reuse(
    mirror: &mut Mirror,
    now: u64,
    stage: &Stage,
    sink: &mut impl BlobSink,
) -> Result<usize, Error> {
    mirror.advance(now)?;
    let mut count = 0;
    for (hash, bytes) in mirror.missing(stage)? {
        let result = sink.lookup_and_pin(stage, hash, bytes);
        match result {
            Ok(None) => {}
            Ok(Some(stored)) => {
                if let Err(e) = observe(mirror, now, stage, hash, bytes, stored) {
                    mirror.abort(stage)?;
                    return Err(e);
                }
                count += 1;
            }
            Err(e) => {
                mirror.abort(stage)?;
                return Err(e);
            }
        }
    }
    Ok(count)
}
/// Consume a complete receiver only after its full digest has verified.
/// The adapter is responsible for a durable pin, not the receiver.
pub fn accept(
    mirror: &mut Mirror,
    now: u64,
    stage: &Stage,
    receiver: Receiver,
    sink: &mut impl BlobSink,
) -> Result<(), Error> {
    let hash = receiver.hash;
    let total = receiver.total;
    let bytes = receiver.finish(mirror, now, stage)?;
    let result = sink
        .store_and_pin(stage, hash, &bytes)
        .and_then(|stored| observe(mirror, now, stage, hash, total, stored));
    if result.is_err() {
        mirror.abort(stage)?;
    }
    result
}
