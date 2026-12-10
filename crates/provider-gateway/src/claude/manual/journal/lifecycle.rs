//! Bounded append-only process observations. Not OS proof or authentication.
//! The private journal directory must be protected by the trusted host.
use super::Error;
use crate::claude::manual::ProcessRef;
use ai_domain::EvidenceId;
use sha2::{Digest, Sha256};

pub(super) const MAX_BYTES: usize = 4096;
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Lifecycle {
    pub process: Option<ProcessRef>,
    pub spawn_evidence: Option<EvidenceId>,
    pub resume_requested: bool,
    pub resume_acknowledged: bool,
    pub stop_requested: bool,
    pub stop_acknowledged: bool,
    pub direct_child_exited: bool,
}
pub(super) enum Event<'a> {
    Spawn(&'a ProcessRef, &'a EvidenceId),
    Resume,
    ResumeAck,
    Stop,
    StopAck,
    Exit(&'a ProcessRef),
}
fn hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes { out.push(HEX[(b >> 4) as usize] as char); out.push(HEX[(b & 15) as usize] as char); }
    out
}
fn process(pid: &str, start: &str) -> Result<ProcessRef, Error> {
    let pid: u32 = pid.parse().map_err(|_| Error::Corrupt)?;
    let start_identity: u64 = start.parse().map_err(|_| Error::Corrupt)?;
    if pid == 0 || start_identity == 0 { return Err(Error::Corrupt); }
    Ok(ProcessRef { pid, start_identity })
}
impl Lifecycle {
    fn apply(&mut self, e: Event<'_>) -> Result<(), Error> {
        match e {
            Event::Spawn(p, ev) if self.process.is_none() && !self.stop_requested &&
                p.pid != 0 && p.start_identity != 0 => {
                self.process = Some(p.clone()); self.spawn_evidence = Some(ev.clone());
            }
            Event::Resume if self.process.is_some() && !self.resume_requested &&
                !self.stop_requested && !self.direct_child_exited => self.resume_requested = true,
            Event::ResumeAck if self.resume_requested && !self.resume_acknowledged &&
                !self.stop_requested && !self.direct_child_exited => self.resume_acknowledged = true,
            Event::Stop if !self.stop_requested => self.stop_requested = true,
            Event::StopAck if self.stop_requested && !self.stop_acknowledged =>
                self.stop_acknowledged = true,
            Event::Exit(p) if self.process.as_ref() == Some(p) && !self.direct_child_exited =>
                self.direct_child_exited = true,
            _ => return Err(Error::Correlation),
        }
        Ok(())
    }
}
/// Each line binds the review digest, ordinal and canonical event to a checksum.
/// Partial, reordered, duplicate or foreign lines fail closed.
fn line(review: &[u8;32], ordinal: usize, event: &str) -> String {
    let body = format!("v1 {} {ordinal} {event}", hex(review));
    let checksum = hex(&Sha256::digest(body.as_bytes()));
    format!("{body} {checksum}\n")
}
pub(super) fn decode(bytes: &[u8], review: &[u8;32]) -> Result<(Lifecycle, usize), Error> {
    if bytes.len() > MAX_BYTES || (!bytes.is_empty() && bytes.last() != Some(&b'\n')) {
        return Err(Error::Corrupt);
    }
    let text = std::str::from_utf8(bytes).map_err(|_| Error::Corrupt)?;
    let mut state = Lifecycle::default(); let mut count = 0usize;
    for raw in text.lines() {
        count += 1;
        if count > 6 { return Err(Error::Corrupt); }
        let fields: Vec<&str> = raw.split(' ').collect();
        let event = match fields.as_slice() {
            ["v1", _, _, "spawn", pid, start, ev, _] => {
                let p = process(pid, start)?;
                let e = EvidenceId::parse(ev).map_err(|_| Error::Corrupt)?;
                state.apply(Event::Spawn(&p, &e)).map_err(|_| Error::Corrupt)?;
                format!("spawn {} {} {}", p.pid, p.start_identity, e.as_str())
            }
            ["v1", _, _, "resume", _] => {
                state.apply(Event::Resume).map_err(|_| Error::Corrupt)?; "resume".into()
            }
            ["v1", _, _, "resume-ack", _] => {
                state.apply(Event::ResumeAck).map_err(|_| Error::Corrupt)?; "resume-ack".into()
            }
            ["v1", _, _, "stop", _] => {
                state.apply(Event::Stop).map_err(|_| Error::Corrupt)?; "stop".into()
            }
            ["v1", _, _, "stop-ack", _] => {
                state.apply(Event::StopAck).map_err(|_| Error::Corrupt)?; "stop-ack".into()
            }
            ["v1", _, _, "exit", pid, start, _] => {
                let p = process(pid, start)?;
                state.apply(Event::Exit(&p)).map_err(|_| Error::Corrupt)?;
                format!("exit {} {}", p.pid, p.start_identity)
            }
            _ => return Err(Error::Corrupt),
        };
        if line(review, count, &event).trim_end_matches('\n') != raw {
            return Err(Error::Corrupt);
        }
    }
    Ok((state, count))
}
pub(super) fn append(bytes: &[u8], review: &[u8;32], event: Event<'_>) -> Result<Vec<u8>, Error> {
    let (mut state, count) = decode(bytes, review)?;
    let body = match &event {
        Event::Spawn(p, ev) => format!("spawn {} {} {}", p.pid, p.start_identity, ev.as_str()),
        Event::Resume => "resume".into(),
        Event::ResumeAck => "resume-ack".into(),
        Event::Stop => "stop".into(),
        Event::StopAck => "stop-ack".into(),
        Event::Exit(p) => format!("exit {} {}", p.pid, p.start_identity),
    };
    state.apply(event)?;
    let next = line(review, count + 1, &body).into_bytes();
    if bytes.len() + next.len() > MAX_BYTES { return Err(Error::Corrupt); }
    Ok(next)
}
