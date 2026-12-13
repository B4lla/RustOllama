//! Bounded append-only process observations. Not OS proof or authentication.
//! The private journal directory must be protected by the trusted host.
use super::Error;
use crate::claude::manual::ProcessRef;
use ai_domain::EvidenceId;
use sha2::{Digest, Sha256};

pub(super) const MAX_BYTES: usize = 4096;
/// Historical correlation only, not a retained kernel handle or authority.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GroupIdentity {
    pub device: u64,
    pub inode: u64,
}
impl GroupIdentity {
    fn valid(self) -> bool {
        self.inode != 0
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupPlan {
    pub boot_id: String,
    pub parent: GroupIdentity,
    pub name: String,
}
impl GroupPlan {
    fn valid(&self) -> bool {
        let boot = self.boot_id.as_bytes();
        let boot_valid = boot.len() == 36
            && boot.iter().enumerate().all(|(i, b)| {
                if matches!(i, 8 | 13 | 18 | 23) {
                    *b == b'-'
                } else {
                    b.is_ascii_digit() || (b'a'..=b'f').contains(b)
                }
            });
        let name_valid = self.name.strip_prefix("rust-ai-claude-").is_some_and(|s| {
            s.len() == 32
                && s.bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        });
        boot_valid && name_valid && self.parent.valid()
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Lifecycle {
    pub group_plan: Option<GroupPlan>,
    pub group_created: Option<GroupIdentity>,
    pub group_removed: bool,
    pub process: Option<ProcessRef>,
    pub spawn_evidence: Option<EvidenceId>,
    pub resume_requested: bool,
    pub resume_acknowledged: bool,
    pub stop_requested: bool,
    pub stop_acknowledged: bool,
    pub direct_child_exited: bool,
}
pub(super) enum Event<'a> {
    GroupPlan(&'a GroupPlan),
    GroupCreated(GroupIdentity),
    GroupRemoved,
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
    for b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 15) as usize] as char);
    }
    out
}
fn process(pid: &str, start: &str) -> Result<ProcessRef, Error> {
    let pid: u32 = pid.parse().map_err(|_| Error::Corrupt)?;
    let start_identity: u64 = start.parse().map_err(|_| Error::Corrupt)?;
    if pid == 0 || start_identity == 0 {
        return Err(Error::Corrupt);
    }
    Ok(ProcessRef {
        pid,
        start_identity,
    })
}
impl Lifecycle {
    fn apply(&mut self, e: Event<'_>) -> Result<(), Error> {
        match e {
            Event::GroupPlan(plan)
                if self.group_plan.is_none()
                    && self.process.is_none()
                    && !self.stop_requested
                    && plan.valid() =>
            {
                self.group_plan = Some(plan.clone())
            }
            Event::GroupCreated(id)
                if self.group_plan.as_ref().is_some_and(|p| {
                    id.valid() && p.parent.device == id.device && p.parent != id
                }) && self.group_created.is_none()
                    && self.process.is_none()
                    && !self.stop_requested =>
            {
                self.group_created = Some(id)
            }
            Event::GroupRemoved if self.group_created.is_some() && !self.group_removed => {
                self.group_removed = true
            }
            Event::Spawn(p, ev)
                if self.process.is_none()
                    && !self.stop_requested
                    && p.pid != 0
                    && p.start_identity != 0
                    && !self.group_removed
                    && (self.group_plan.is_none() || self.group_created.is_some()) =>
            {
                self.process = Some(p.clone());
                self.spawn_evidence = Some(ev.clone());
            }
            Event::Resume
                if self.process.is_some()
                    && !self.resume_requested
                    && !self.stop_requested
                    && !self.direct_child_exited
                    && !self.group_removed =>
            {
                self.resume_requested = true
            }
            Event::ResumeAck
                if self.resume_requested
                    && !self.resume_acknowledged
                    && !self.stop_requested
                    && !self.direct_child_exited
                    && !self.group_removed =>
            {
                self.resume_acknowledged = true
            }
            Event::Stop if !self.stop_requested => self.stop_requested = true,
            Event::StopAck if self.stop_requested && !self.stop_acknowledged => {
                self.stop_acknowledged = true
            }
            Event::Exit(p) if self.process.as_ref() == Some(p) && !self.direct_child_exited => {
                self.direct_child_exited = true
            }
            _ => return Err(Error::Correlation),
        }
        Ok(())
    }
}
/// Each line binds the review digest, ordinal and canonical event to a checksum.
/// Partial, reordered, duplicate or foreign lines fail closed.
fn line(review: &[u8; 32], ordinal: usize, event: &str) -> String {
    let body = format!("v1 {} {ordinal} {event}", hex(review));
    let checksum = hex(&Sha256::digest(body.as_bytes()));
    format!("{body} {checksum}\n")
}
pub(super) fn decode(bytes: &[u8], review: &[u8; 32]) -> Result<(Lifecycle, usize), Error> {
    if bytes.len() > MAX_BYTES || (!bytes.is_empty() && bytes.last() != Some(&b'\n')) {
        return Err(Error::Corrupt);
    }
    let text = std::str::from_utf8(bytes).map_err(|_| Error::Corrupt)?;
    let mut state = Lifecycle::default();
    let mut count = 0usize;
    for raw in text.lines() {
        count += 1;
        if count > 9 {
            return Err(Error::Corrupt);
        }
        let fields: Vec<&str> = raw.split(' ').collect();
        let event = match fields.as_slice() {
            ["v1", _, _, "group-plan", boot, dev, ino, name, _] => {
                let plan = GroupPlan {
                    boot_id: (*boot).into(),
                    parent: GroupIdentity {
                        device: dev.parse().map_err(|_| Error::Corrupt)?,
                        inode: ino.parse().map_err(|_| Error::Corrupt)?,
                    },
                    name: (*name).into(),
                };
                state
                    .apply(Event::GroupPlan(&plan))
                    .map_err(|_| Error::Corrupt)?;
                format!(
                    "group-plan {} {} {} {}",
                    plan.boot_id, plan.parent.device, plan.parent.inode, plan.name
                )
            }
            ["v1", _, _, "group-created", dev, ino, _] => {
                let id = GroupIdentity {
                    device: dev.parse().map_err(|_| Error::Corrupt)?,
                    inode: ino.parse().map_err(|_| Error::Corrupt)?,
                };
                state
                    .apply(Event::GroupCreated(id))
                    .map_err(|_| Error::Corrupt)?;
                format!("group-created {} {}", id.device, id.inode)
            }
            ["v1", _, _, "group-removed", _] => {
                state
                    .apply(Event::GroupRemoved)
                    .map_err(|_| Error::Corrupt)?;
                "group-removed".into()
            }
            ["v1", _, _, "spawn", pid, start, ev, _] => {
                let p = process(pid, start)?;
                let e = EvidenceId::parse(ev).map_err(|_| Error::Corrupt)?;
                state
                    .apply(Event::Spawn(&p, &e))
                    .map_err(|_| Error::Corrupt)?;
                format!("spawn {} {} {}", p.pid, p.start_identity, e.as_str())
            }
            ["v1", _, _, "resume", _] => {
                state.apply(Event::Resume).map_err(|_| Error::Corrupt)?;
                "resume".into()
            }
            ["v1", _, _, "resume-ack", _] => {
                state.apply(Event::ResumeAck).map_err(|_| Error::Corrupt)?;
                "resume-ack".into()
            }
            ["v1", _, _, "stop", _] => {
                state.apply(Event::Stop).map_err(|_| Error::Corrupt)?;
                "stop".into()
            }
            ["v1", _, _, "stop-ack", _] => {
                state.apply(Event::StopAck).map_err(|_| Error::Corrupt)?;
                "stop-ack".into()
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
pub(super) fn append(bytes: &[u8], review: &[u8; 32], event: Event<'_>) -> Result<Vec<u8>, Error> {
    let (mut state, count) = decode(bytes, review)?;
    let body = match &event {
        Event::GroupPlan(plan) => format!(
            "group-plan {} {} {} {}",
            plan.boot_id, plan.parent.device, plan.parent.inode, plan.name
        ),
        Event::GroupCreated(id) => format!("group-created {} {}", id.device, id.inode),
        Event::GroupRemoved => "group-removed".into(),
        Event::Spawn(p, ev) => format!("spawn {} {} {}", p.pid, p.start_identity, ev.as_str()),
        Event::Resume => "resume".into(),
        Event::ResumeAck => "resume-ack".into(),
        Event::Stop => "stop".into(),
        Event::StopAck => "stop-ack".into(),
        Event::Exit(p) => format!("exit {} {}", p.pid, p.start_identity),
    };
    state.apply(event)?;
    let next = line(review, count + 1, &body).into_bytes();
    if bytes.len() + next.len() > MAX_BYTES {
        return Err(Error::Corrupt);
    }
    Ok(next)
}
