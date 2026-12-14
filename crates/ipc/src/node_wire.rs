//! Offline D152/D157 workspace wire profile. Not a listener, gRPC service,
//! TLS implementation or permission check. Host supplies an independently
//! authenticated and authorized session binding before constructing Gate.
use crate::frame::{self, FrameError, FrameKind};
use prost::Message;
use sha2::{Digest, Sha256};
use std::{
    fmt,
    io::{Read, Write},
};
pub const HEARTBEAT: u64 = 1;
pub const CANCEL: u64 = 2;
pub const MANIFEST: u64 = 4;
pub const CHUNKS: u64 = 8;
pub const RESUME: u64 = 16;
pub const WORKSPACE_V1: u64 = HEARTBEAT | CANCEL | MANIFEST | CHUNKS | RESUME;
pub const MAX_CONTROL: u32 = 4 * 1024 * 1024;
// Reserve space for protobuf envelope and length prefix within D04's
// 256 KiB blob frame. A v38 receive plan must use the negotiated size.
pub const MAX_CHUNK: u32 = 256 * 1024 - 512;
pub const MAX_MANIFEST: u32 = 4 * 1024 * 1024;
pub const MAX_SLOTS: u32 = 65536;
pub const MAX_NEEDS: usize = 128;
pub type Hash = [u8; 32];

#[derive(Debug)]
pub enum Error {
    Invalid,
    Incompatible,
    Limit,
    Binding,
    Replay,
    Gap,
    Closed,
    Frame(FrameError),
    Digest,
}
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Invalid => "invalid node message",
            Self::Incompatible => "incompatible node profile",
            Self::Limit => "node protocol limit exceeded",
            Self::Binding => "wrong node session or transfer",
            Self::Replay => "node message replay",
            Self::Gap => "node sequence gap",
            Self::Closed => "node channel closed",
            Self::Frame(_) => "node frame failed",
            Self::Digest => "node content digest mismatch",
        })
    }
}
impl std::error::Error for Error {}
impl From<FrameError> for Error {
    fn from(e: FrameError) -> Self {
        Self::Frame(e)
    }
}
pub type Result<T> = std::result::Result<T, Error>;
fn hash(bytes: &[u8]) -> Result<Hash> {
    let out: Hash = bytes.try_into().map_err(|_| Error::Invalid)?;
    if out == [0; 32] {
        return Err(Error::Invalid);
    }
    Ok(out)
}
fn present(h: Hash) -> bool {
    h != [0; 32]
}
#[derive(Clone, PartialEq, Message)]
pub struct Hello {
    #[prost(uint32, tag = "1")]
    pub major: u32,
    #[prost(uint32, tag = "2")]
    pub minor: u32,
    #[prost(uint64, tag = "3")]
    pub capabilities: u64,
    #[prost(uint32, tag = "4")]
    pub control_bytes: u32,
    #[prost(uint32, tag = "5")]
    pub chunk_bytes: u32,
    #[prost(uint32, tag = "6")]
    pub manifest_bytes: u32,
    #[prost(uint32, tag = "7")]
    pub slots: u32,
    #[prost(uint64, tag = "8")]
    pub transfer_bytes: u64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Negotiated {
    pub minor: u32,
    pub control_bytes: u32,
    pub chunk_bytes: u32,
    pub manifest_bytes: u32,
    pub slots: u32,
    pub transfer_bytes: u64,
}
fn check_hello(h: &Hello) -> Result<()> {
    if h.major != 1 || h.capabilities & WORKSPACE_V1 != WORKSPACE_V1 {
        return Err(Error::Incompatible);
    }
    if !(1024..=MAX_CONTROL).contains(&h.control_bytes)
        || !(1..=MAX_CHUNK).contains(&h.chunk_bytes)
        || !(1..=MAX_MANIFEST).contains(&h.manifest_bytes)
        || !(1..=MAX_SLOTS).contains(&h.slots)
        || h.transfer_bytes == 0
    {
        return Err(Error::Limit);
    }
    Ok(())
}
pub fn negotiate_workspace(local: &Hello, remote: &Hello) -> Result<Negotiated> {
    check_hello(local)?;
    check_hello(remote)?;
    // Only v1.0 is implemented. Future offered minor/bits grant nothing.
    Ok(Negotiated {
        minor: 0,
        control_bytes: local.control_bytes.min(remote.control_bytes),
        chunk_bytes: local.chunk_bytes.min(remote.chunk_bytes),
        manifest_bytes: local.manifest_bytes.min(remote.manifest_bytes),
        slots: local.slots.min(remote.slots),
        transfer_bytes: local.transfer_bytes.min(remote.transfer_bytes),
    })
}
fn valid_limits(n: Negotiated) -> bool {
    n.minor == 0
        && (1024..=MAX_CONTROL).contains(&n.control_bytes)
        && (1..=MAX_CHUNK).contains(&n.chunk_bytes)
        && (1..=MAX_MANIFEST).contains(&n.manifest_bytes)
        && (1..=MAX_SLOTS).contains(&n.slots)
        && n.transfer_bytes > 0
}
/// Trusted host values, never derived from peer claims. Channel nonce must
/// be fresh across reconnects; grant_digest binds project/job/direction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Binding {
    pub channel: Hash,
    pub epoch: u64,
    pub generation: u64,
    pub grant_digest: Hash,
}
impl Binding {
    fn valid(self) -> bool {
        present(self.channel) && present(self.grant_digest) && self.epoch > 0 && self.generation > 0
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Transfer {
    pub plan: Hash,
    pub manifest: Hash,
    pub manifest_bytes: u32,
    pub logical_bytes: u64,
    pub payload_bytes: u64,
    pub file_slots: u32,
}
impl Transfer {
    fn valid(self, n: Negotiated) -> bool {
        present(self.plan)
            && present(self.manifest)
            && (1..=n.manifest_bytes).contains(&self.manifest_bytes)
            && self.payload_bytes <= self.logical_bytes
            && self.logical_bytes <= n.transfer_bytes
            && self.file_slots <= n.slots
            && (self.payload_bytes == 0) == (self.file_slots == 0)
            && self.payload_bytes >= u64::from(self.file_slots)
            && self.payload_bytes <= u64::from(self.file_slots) * u64::from(n.chunk_bytes)
            && self.manifest_bytes.div_ceil(n.chunk_bytes) <= n.slots
    }
}
#[derive(Clone, PartialEq, Message)]
pub struct Fence {
    #[prost(bytes = "vec", tag = "1")]
    pub channel: Vec<u8>,
    #[prost(uint64, tag = "2")]
    pub epoch: u64,
    #[prost(uint64, tag = "3")]
    pub generation: u64,
    #[prost(bytes = "vec", tag = "4")]
    pub grant_digest: Vec<u8>,
    #[prost(bytes = "vec", tag = "5")]
    pub plan: Vec<u8>,
    #[prost(uint64, tag = "6")]
    pub sequence: u64,
}
impl Fence {
    pub fn new(binding: Binding, plan: Hash, sequence: u64) -> Self {
        Self {
            channel: binding.channel.to_vec(),
            epoch: binding.epoch,
            generation: binding.generation,
            grant_digest: binding.grant_digest.to_vec(),
            plan: plan.to_vec(),
            sequence,
        }
    }
    fn check(&self, b: Binding, t: Transfer) -> Result<()> {
        if hash(&self.channel)? != b.channel
            || self.epoch != b.epoch
            || self.generation != b.generation
            || hash(&self.grant_digest)? != b.grant_digest
            || hash(&self.plan)? != t.plan
        {
            return Err(Error::Binding);
        }
        Ok(())
    }
}
#[derive(Clone, PartialEq, Message)]
pub struct Offer {
    #[prost(bytes = "vec", tag = "1")]
    pub manifest: Vec<u8>,
    #[prost(uint32, tag = "2")]
    pub manifest_bytes: u32,
    #[prost(uint64, tag = "3")]
    pub logical_bytes: u64,
    #[prost(uint64, tag = "4")]
    pub payload_bytes: u64,
    #[prost(uint32, tag = "5")]
    pub file_slots: u32,
}
impl From<Transfer> for Offer {
    fn from(t: Transfer) -> Self {
        Self {
            manifest: t.manifest.to_vec(),
            manifest_bytes: t.manifest_bytes,
            logical_bytes: t.logical_bytes,
            payload_bytes: t.payload_bytes,
            file_slots: t.file_slots,
        }
    }
}
#[derive(Clone, PartialEq, Message)]
pub struct Slot {
    /// ordinal zero is manifest; positive ordinal is canonical file representative.
    #[prost(uint32, tag = "1")]
    pub ordinal: u32,
    #[prost(uint32, tag = "2")]
    pub index: u32,
}
#[derive(Clone, PartialEq, Message)]
pub struct Need {
    #[prost(message, repeated, tag = "1")]
    pub slots: Vec<Slot>,
}
#[derive(Clone, PartialEq, Message)]
pub struct Ack {
    #[prost(message, optional, tag = "1")]
    pub slot: Option<Slot>,
    #[prost(bytes = "vec", tag = "2")]
    pub hash: Vec<u8>,
}
#[derive(Clone, PartialEq, Message)]
pub struct Cancel {
    #[prost(uint32, tag = "1")]
    pub reason: u32,
}
#[derive(Clone, PartialEq, Message)]
pub struct Finish {
    #[prost(bytes = "vec", tag = "1")]
    pub manifest: Vec<u8>,
    #[prost(bytes = "vec", tag = "2")]
    pub receipt: Vec<u8>,
}
#[derive(Clone, PartialEq, Message)]
pub struct Heartbeat {}
#[derive(Clone, PartialEq, Message)]
pub struct Control {
    #[prost(message, optional, tag = "1")]
    pub fence: Option<Fence>,
    #[prost(oneof = "control::Body", tags = "2,3,4,5,6,7")]
    pub body: Option<control::Body>,
}
pub mod control {
    #[derive(Clone, PartialEq, prost::Oneof)]
    pub enum Body {
        #[prost(message, tag = "2")]
        Offer(super::Offer),
        #[prost(message, tag = "3")]
        Need(super::Need),
        #[prost(message, tag = "4")]
        Ack(super::Ack),
        #[prost(message, tag = "5")]
        Cancel(super::Cancel),
        #[prost(message, tag = "6")]
        Finish(super::Finish),
        #[prost(message, tag = "7")]
        Heartbeat(super::Heartbeat),
    }
}
#[derive(Clone, PartialEq, Message)]
pub struct Data {
    #[prost(message, optional, tag = "1")]
    pub fence: Option<Fence>,
    #[prost(message, optional, tag = "2")]
    pub slot: Option<Slot>,
    #[prost(bytes = "vec", tag = "3")]
    pub hash: Vec<u8>,
    #[prost(bytes = "vec", tag = "4")]
    pub payload: Vec<u8>,
}
fn slot_key(s: &Slot) -> (u32, u32) {
    (s.ordinal, s.index)
}
/// Exact nonempty, non-reused file representative from the reviewed v38
/// descriptor. Hash and offsets are still checked by the persistent receiver.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileSlots {
    pub ordinal: u32,
    pub bytes: u64,
}
#[derive(Debug)]
pub struct SlotTable {
    files: Vec<FileSlots>,
}
impl SlotTable {
    pub fn new(files: &[FileSlots], n: Negotiated, t: Transfer) -> Result<Self> {
        if !valid_limits(n)
            || !t.valid(n)
            || files.len() > 4096
            || files.windows(2).any(|p| p[0].ordinal >= p[1].ordinal)
        {
            return Err(Error::Invalid);
        }
        let mut bytes = 0u64;
        let mut slots = 0u64;
        for f in files {
            if !(1..=4096).contains(&f.ordinal) || f.bytes == 0 {
                return Err(Error::Invalid);
            }
            bytes = bytes.checked_add(f.bytes).ok_or(Error::Limit)?;
            slots = slots
                .checked_add(f.bytes.div_ceil(u64::from(n.chunk_bytes)))
                .ok_or(Error::Limit)?;
        }
        if bytes != t.payload_bytes || slots != u64::from(t.file_slots) {
            return Err(Error::Binding);
        }
        Ok(Self {
            files: files.to_vec(),
        })
    }
    fn len(&self, s: &Slot, n: Negotiated) -> Option<usize> {
        let f = self.files.get(
            self.files
                .binary_search_by_key(&s.ordinal, |f| f.ordinal)
                .ok()?,
        )?;
        let offset = u64::from(s.index) * u64::from(n.chunk_bytes);
        let remain = f.bytes.checked_sub(offset)?;
        (remain > 0).then_some(remain.min(u64::from(n.chunk_bytes)) as usize)
    }
}
fn slot_len(s: &Slot, n: Negotiated, t: Transfer, table: Option<&SlotTable>) -> Option<usize> {
    if s.ordinal == 0 {
        if s.index >= t.manifest_bytes.div_ceil(n.chunk_bytes) {
            return None;
        }
        Some((t.manifest_bytes - s.index * n.chunk_bytes).min(n.chunk_bytes) as usize)
    } else {
        table?.len(s, n)
    }
}
fn check_sequence(last: u64, next: u64) -> Result<()> {
    if next <= last {
        return Err(Error::Replay);
    }
    if last.checked_add(1) != Some(next) {
        return Err(Error::Gap);
    }
    Ok(())
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Source,
    Receiver,
}
/// Inbound validation only. The caller must close the transport on any
/// error, and must validate the positive file ordinal/index against v38
/// before staging it. Acknowledgements are assertions, not remote proof.
pub struct Gate {
    binding: Binding,
    transfer: Transfer,
    limits: Negotiated,
    local: Role,
    control_seq: u64,
    data_seq: u64,
    offered: bool,
    closed: bool,
    slots: Option<SlotTable>,
}
impl Gate {
    pub fn new(
        binding: Binding,
        transfer: Transfer,
        limits: Negotiated,
        local: Role,
    ) -> Result<Self> {
        if !binding.valid() || !valid_limits(limits) || !transfer.valid(limits) {
            return Err(Error::Invalid);
        }
        Ok(Self {
            binding,
            transfer,
            limits,
            local,
            control_seq: 0,
            data_seq: 0,
            offered: false,
            closed: false,
            slots: None,
        })
    }
    pub fn close(&mut self) {
        self.closed = true;
    }
    pub fn closed(&self) -> bool {
        self.closed
    }
    pub fn control_sequence(&self) -> u64 {
        self.control_seq
    }
    pub fn data_sequence(&self) -> u64 {
        self.data_seq
    }
    /// Trusted host has checked the exact v38 descriptor against the offer
    /// and grant. This method checks the shape, not manifest semantics.
    pub fn attach_file_slots(&mut self, files: &[FileSlots]) -> Result<()> {
        if self.closed || self.slots.is_some() || (self.local == Role::Receiver && !self.offered) {
            return Err(Error::Closed);
        }
        self.slots = Some(SlotTable::new(files, self.limits, self.transfer)?);
        Ok(())
    }
    /// The source adapter has handed the exact offer to its control writer.
    /// No assertion about delivery; failure must close the channel.
    pub fn mark_offer_sent(&mut self, offer: &Offer) -> Result<()> {
        if self.closed
            || self.local != Role::Source
            || self.offered
            || offer != &Offer::from(self.transfer)
        {
            return Err(Error::Invalid);
        }
        self.offered = true;
        Ok(())
    }
    fn control_inner(&mut self, msg: &Control) -> Result<()> {
        if self.closed {
            return Err(Error::Closed);
        }
        if msg.encoded_len() > self.limits.control_bytes as usize {
            return Err(Error::Limit);
        }
        let f = msg.fence.as_ref().ok_or(Error::Invalid)?;
        f.check(self.binding, self.transfer)?;
        check_sequence(self.control_seq, f.sequence)?;
        use control::Body;
        match msg.body.as_ref().ok_or(Error::Invalid)? {
            Body::Heartbeat(_) => {}
            Body::Cancel(c) if (1..=4).contains(&c.reason) => {
                self.closed = true;
            }
            Body::Offer(o) if self.local == Role::Receiver && !self.offered => {
                if o != &Offer::from(self.transfer) {
                    return Err(Error::Binding);
                }
                self.offered = true;
            }
            Body::Need(n) if self.local == Role::Source && self.offered => {
                if n.slots.is_empty()
                    || n.slots.len() > MAX_NEEDS
                    || n.slots.iter().any(|s| {
                        slot_len(s, self.limits, self.transfer, self.slots.as_ref()).is_none()
                    })
                    || n.slots
                        .windows(2)
                        .any(|p| slot_key(&p[0]) >= slot_key(&p[1]))
                {
                    return Err(Error::Invalid);
                }
            }
            Body::Ack(a) if self.local == Role::Source && self.offered => {
                if slot_len(
                    a.slot.as_ref().ok_or(Error::Invalid)?,
                    self.limits,
                    self.transfer,
                    self.slots.as_ref(),
                )
                .is_none()
                {
                    return Err(Error::Invalid);
                }
                hash(&a.hash)?;
            }
            Body::Finish(f) if self.local == Role::Source && self.offered => {
                if hash(&f.manifest)? != self.transfer.manifest {
                    return Err(Error::Binding);
                }
                hash(&f.receipt)?;
                // A declared finish closes this channel, not the resource lease.
                self.closed = true;
            }
            _ => return Err(Error::Invalid),
        }
        self.control_seq = f.sequence;
        Ok(())
    }
    pub fn accept_control(&mut self, msg: &Control) -> Result<()> {
        let r = self.control_inner(msg);
        if r.is_err() {
            self.closed = true;
        }
        r
    }
    fn data_inner(&mut self, msg: &Data) -> Result<()> {
        if self.closed {
            return Err(Error::Closed);
        }
        if self.local != Role::Receiver || !self.offered {
            return Err(Error::Invalid);
        }
        let f = msg.fence.as_ref().ok_or(Error::Invalid)?;
        f.check(self.binding, self.transfer)?;
        check_sequence(self.data_seq, f.sequence)?;
        let slot = msg.slot.as_ref().ok_or(Error::Invalid)?;
        let len = slot_len(slot, self.limits, self.transfer, self.slots.as_ref())
            .ok_or(Error::Invalid)?;
        if msg.payload.len() != len || msg.encoded_len() > frame::MAX_BLOB_CHUNK_BYTES {
            return Err(Error::Limit);
        }
        if hash(&msg.hash)? != <[u8; 32]>::from(Sha256::digest(&msg.payload)) {
            return Err(Error::Digest);
        }
        self.data_seq = f.sequence;
        Ok(())
    }
    pub fn accept_data(&mut self, msg: &Data) -> Result<()> {
        let r = self.data_inner(msg);
        if r.is_err() {
            self.closed = true;
        }
        r
    }
}
// Strict v1.0 lab encoding: reject unknown fields, duplicates, alternate
// field order and noncanonical varints by requiring a prost round trip.
// Future profile versions require separate compatibility tests.
fn decode<M: Message + Default>(bytes: &[u8], limit: usize) -> Result<M> {
    if bytes.is_empty() || bytes.len() > limit {
        return Err(Error::Limit);
    }
    let msg = M::decode(bytes).map_err(|_| Error::Invalid)?;
    if msg.encode_to_vec() != bytes {
        return Err(Error::Invalid);
    }
    Ok(msg)
}
fn read<M: Message + Default>(
    reader: &mut impl Read,
    kind: FrameKind,
    limit: usize,
) -> Result<Option<M>> {
    // Reject the negotiated length before allocating or reading its body.
    frame::read_frame_limited(reader, kind, limit)?
        .map(|b| decode(&b, limit))
        .transpose()
}
fn write<M: Message>(
    writer: &mut impl Write,
    kind: FrameKind,
    limit: usize,
    msg: &M,
) -> Result<()> {
    if msg.encoded_len() == 0 || msg.encoded_len() > limit {
        return Err(Error::Limit);
    }
    frame::write_frame(writer, kind, &msg.encode_to_vec())?;
    Ok(())
}
pub fn read_hello(r: &mut impl Read) -> Result<Option<Hello>> {
    read(r, FrameKind::Control, 1024)
}
pub fn write_hello(w: &mut impl Write, msg: &Hello) -> Result<()> {
    check_hello(msg)?;
    write(w, FrameKind::Control, 1024, msg)
}
pub fn read_control(r: &mut impl Read, n: Negotiated) -> Result<Option<Control>> {
    if !valid_limits(n) {
        return Err(Error::Invalid);
    }
    read(r, FrameKind::Control, n.control_bytes as usize)
}
pub fn write_control(w: &mut impl Write, n: Negotiated, msg: &Control) -> Result<()> {
    if !valid_limits(n) {
        return Err(Error::Invalid);
    }
    write(w, FrameKind::Control, n.control_bytes as usize, msg)
}
fn data_limit(n: Negotiated) -> usize {
    (n.chunk_bytes as usize + 512).min(frame::MAX_BLOB_CHUNK_BYTES)
}
pub fn read_data(r: &mut impl Read, n: Negotiated) -> Result<Option<Data>> {
    if !valid_limits(n) {
        return Err(Error::Invalid);
    }
    read(r, FrameKind::BlobChunk, data_limit(n))
}
pub fn write_data(w: &mut impl Write, n: Negotiated, msg: &Data) -> Result<()> {
    if !valid_limits(n) || msg.payload.len() > n.chunk_bytes as usize {
        return Err(Error::Limit);
    }
    write(w, FrameKind::BlobChunk, data_limit(n), msg)
}

/// Bounded manifest byte assembly. Only ordered manifest slots accepted;
/// file payloads remain on v38's independent, out-of-order journal. Do not
/// interpret or import the resulting bytes until a host validates schema,
/// paths, scope and grants. No durable bootstrap between databases here.
pub struct ManifestAssembler {
    expected: Hash,
    bytes: Vec<u8>,
    size: usize,
    chunk: usize,
    next: u32,
    failed: bool,
}
impl ManifestAssembler {
    pub fn new(t: Transfer, n: Negotiated) -> Result<Self> {
        if !valid_limits(n) || !t.valid(n) {
            return Err(Error::Invalid);
        }
        let size = t.manifest_bytes as usize;
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(size).map_err(|_| Error::Limit)?;
        Ok(Self {
            expected: t.manifest,
            bytes,
            size,
            chunk: n.chunk_bytes as usize,
            next: 0,
            failed: false,
        })
    }
    pub fn push(&mut self, msg: &Data) -> Result<()> {
        let result = (|| {
            if self.failed || self.bytes.len() == self.size {
                return Err(Error::Closed);
            }
            let s = msg.slot.as_ref().ok_or(Error::Invalid)?;
            if s.ordinal != 0
                || s.index != self.next
                || msg.payload.len() != (self.size - self.bytes.len()).min(self.chunk)
                || hash(&msg.hash)? != <[u8; 32]>::from(Sha256::digest(&msg.payload))
            {
                return Err(Error::Invalid);
            }
            self.bytes.extend_from_slice(&msg.payload);
            self.next = self.next.checked_add(1).ok_or(Error::Limit)?;
            Ok(())
        })();
        if result.is_err() {
            self.failed = true;
        }
        result
    }
    pub fn finish(self) -> Result<Vec<u8>> {
        if self.failed
            || self.bytes.len() != self.size
            || <[u8; 32]>::from(Sha256::digest(&self.bytes)) != self.expected
        {
            return Err(Error::Digest);
        }
        Ok(self.bytes)
    }
}
