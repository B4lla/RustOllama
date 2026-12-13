//! Linux local listener ownership evidence. No arbitrary PID lookup: the
//! PID comes from the retained Child handle. IPv4 loopback only, same network
//! namespace as the worker, exact executable and reduced privilege state.
//! This is an observation, not a proof of RPC protocol or GPU readiness.
use super::{attempt, cleanup::GroupIdentity, stop_intent};
use ai_ipc::credential_result::Hash;
use ai_runtime_llamacpp::rpc_supervisor::{Participant, Ready};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{self, Read},
    net::SocketAddrV4,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};
use tokio::process::Child;

const MAX_TEXT: usize = 1024 * 1024;
const MAX_FDS: usize = 4096;

#[derive(Debug)]
pub enum Error { Binding, Unverified, NotReady, Io(io::Error) }
impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self { Self::Io(error) }
}
#[derive(Clone, Copy)]
pub(super) struct RuntimeIdentity {
    pub dev: u64, pub ino: u64, pub uid: u32, pub gid: u32,
    pub sha256: Hash, pub revision: Hash,
}

fn read(path: &Path) -> Result<String, Error> {
    let mut s = String::new();
    File::open(path)?.take((MAX_TEXT + 1) as u64).read_to_string(&mut s)?;
    if s.len() > MAX_TEXT { return Err(Error::Unverified); }
    Ok(s)
}

fn reduced(status: &str, uid: u32, gid: u32) -> bool {
    let field = |key: &str| status.lines().find_map(|line| line.strip_prefix(key)).map(str::trim);
    for (key, id) in [("Uid:", uid), ("Gid:", gid)] {
        let Some(value) = field(key) else { return false; };
        let ids = value.split_whitespace().map(str::parse::<u32>).collect::<Result<Vec<_>, _>>();
        if ids.ok().as_deref() != Some(&[id; 4]) { return false; }
    }
    field("NoNewPrivs:") == Some("1") && field("Groups:") == Some("")
        && ["CapInh:", "CapPrm:", "CapEff:", "CapBnd:", "CapAmb:"].iter()
            .all(|key| field(key).and_then(|s| u64::from_str_radix(s, 16).ok()) == Some(0))
}

fn listener_inode(table: &str, endpoint: SocketAddrV4) -> Result<u64, Error> {
    let wanted = u32::from_ne_bytes(endpoint.ip().octets());
    let mut found = None;
    for line in table.lines().skip(1) {
        let fields: Vec<_> = line.split_whitespace().take(11).collect();
        if fields.len() < 10 { return Err(Error::Unverified); }
        if fields[3] != "0A" { continue; }
        let (addr, port) = fields[1].split_once(':').ok_or(Error::Unverified)?;
        let port = u16::from_str_radix(port, 16).map_err(|_| Error::Unverified)?;
        if port != endpoint.port() { continue; }
        let addr = u32::from_str_radix(addr, 16).map_err(|_| Error::Unverified)?;
        // Reject other listeners at this port, including wildcard/reuseport.
        if addr != wanted || found.is_some() { return Err(Error::Unverified); }
        let inode = fields[9].parse::<u64>().map_err(|_| Error::Unverified)?;
        if inode == 0 { return Err(Error::Unverified); }
        found = Some(inode);
    }
    found.ok_or(Error::NotReady)
}

fn no_ipv6_listener(table: &str, port: u16) -> Result<(), Error> {
    for line in table.lines().skip(1) {
        let fields: Vec<_> = line.split_whitespace().take(4).collect();
        if fields.len() != 4 { return Err(Error::Unverified); }
        if fields[3] == "0A" {
            let (_, value) = fields[1].split_once(':').ok_or(Error::Unverified)?;
            if u16::from_str_radix(value, 16).map_err(|_| Error::Unverified)? == port {
                return Err(Error::Unverified);
            }
        }
    }
    Ok(())
}

fn owns_socket(proc: &Path, inode: u64) -> Result<(), Error> {
    let expected = PathBuf::from(format!("socket:[{inode}]"));
    let mut found = false;
    for (i, entry) in fs::read_dir(proc.join("fd"))?.enumerate() {
        if i >= MAX_FDS { return Err(Error::Unverified); }
        if fs::read_link(entry?.path())? == expected { found = true; }
    }
    if found { Ok(()) } else { Err(Error::NotReady) }
}

pub(super) fn verify_process(proc: &Path, runtime: RuntimeIdentity, group: &GroupIdentity) -> Result<(), Error> {
    let exe = fs::metadata(proc.join("exe"))?;
    let net = fs::metadata(proc.join("ns/net"))?;
    let ours = fs::metadata("/proc/self/ns/net")?;
    let status = read(&proc.join("status"))?;
    let membership = read(&proc.join("cgroup"))?;
    let expected = group.path().strip_prefix("/sys/fs/cgroup").map_err(|_| Error::Binding)?;
    let expected = format!("/{}", expected.to_str().ok_or(Error::Binding)?);
    let mut groups = membership.lines().filter_map(|line| line.strip_prefix("0::"));
    if (exe.dev(), exe.ino()) != (runtime.dev, runtime.ino)
        || (net.dev(), net.ino()) != (ours.dev(), ours.ino())
        || !reduced(&status, runtime.uid, runtime.gid)
        || groups.next() != Some(expected.as_str()) || groups.next().is_some()
    { return Err(Error::Unverified); }
    Ok(())
}

#[derive(Debug)]
pub struct ListenerObservation {
    participant: Participant,
    endpoint: SocketAddrV4,
    observed_at: u64,
    evidence: Hash,
    listener_inode: u64,
    pid: u32,
}
impl ListenerObservation {
    pub(super) fn same_listener(&self, other: &Self) -> bool {
        self.participant == other.participant && self.endpoint == other.endpoint
            && self.listener_inode == other.listener_inode && self.pid == other.pid
    }
    pub fn endpoint(&self) -> SocketAddrV4 { self.endpoint }
    pub fn observed_at(&self) -> u64 { self.observed_at }
    pub fn evidence(&self) -> Hash { self.evidence }

    pub(super) fn reviewed_ready(&self, runtime_revision: Hash, protocol_revision: Hash,
        protocol_evidence: Hash, data_ready_evidence: Option<Hash>) -> Result<Ready, Error> {
        if [runtime_revision, protocol_revision, protocol_evidence].contains(&[0;32])
            || data_ready_evidence == Some([0;32])
            || data_ready_evidence.is_some() != self.participant.data.is_some()
        { return Err(Error::Binding); }
        let mut h = Sha256::new();
        h.update(b"rustollama.f23.reviewed-runtime-ready.v1");
        h.update(self.evidence);
        h.update(runtime_revision);
        h.update(protocol_revision);
        h.update(protocol_evidence);
        Ok(Ready { fence: self.participant.fence, reservation: self.participant.reservation,
            data: self.participant.data, runtime_revision, protocol_revision,
            process_evidence: h.finalize().into(), data_ready_evidence })
    }
}

pub(super) fn observe(participant: Participant, child: &mut Child, runtime: RuntimeIdentity,
    group: &GroupIdentity, endpoint: SocketAddrV4, now: u64) -> Result<ListenerObservation, Error> {
    if !endpoint.ip().is_loopback() || endpoint.port() < 1024
        || group.participant() != participant || now >= participant.expires_at
    { return Err(Error::Binding); }
    if child.try_wait()?.is_some() { return Err(Error::NotReady); }
    let pid = child.id().ok_or(Error::NotReady)?;
    let proc = PathBuf::from(format!("/proc/{pid}"));
    verify_process(&proc, runtime, group)?;
    let (digest, dev, ino) = super::linux_launch::executable_digest(&proc.join("exe"))
        .map_err(|_| Error::Unverified)?;
    if digest != runtime.sha256 || (dev, ino) != (runtime.dev, runtime.ino) {
        return Err(Error::Unverified);
    }
    let inode = listener_inode(&read(&proc.join("net/tcp"))?, endpoint)?;
    no_ipv6_listener(&read(&proc.join("net/tcp6"))?, endpoint.port())?;
    owns_socket(&proc, inode)?;
    // Recheck identity/ownership after the bounded reads. A changing
    // process or socket is not a stable positive observation.
    verify_process(&proc, runtime, group)?;
    if listener_inode(&read(&proc.join("net/tcp"))?, endpoint)? != inode
        || child.try_wait()?.is_some()
    { return Err(Error::NotReady); }
    no_ipv6_listener(&read(&proc.join("net/tcp6"))?, endpoint.port())?;
    owns_socket(&proc, inode)?;
    let mut h = Sha256::new();
    h.update(b"rustollama.f23.owned-rpc-listener.v1");
    h.update(attempt(stop_intent(participant)).map_err(|_| Error::Binding)?);
    h.update(pid.to_be_bytes());
    h.update(runtime.dev.to_be_bytes());
    h.update(runtime.ino.to_be_bytes());
    h.update(runtime.sha256);
    h.update(runtime.revision);
    h.update(inode.to_be_bytes());
    h.update(endpoint.ip().octets());
    h.update(endpoint.port().to_be_bytes());
    h.update(now.to_be_bytes());
    Ok(ListenerObservation { participant, endpoint, observed_at: now, evidence: h.finalize().into(), listener_inode: inode, pid })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_listener_rejects_wildcard_and_duplicate() {
        let endpoint = SocketAddrV4::new(std::net::Ipv4Addr::LOCALHOST, 50052);
        let addr = u32::from_ne_bytes(endpoint.ip().octets());
        let row = format!("0: {addr:08X}:C384 00000000:0000 0A 0:0 00:0 0 1000 0 12345");
        assert_eq!(listener_inode(&format!("header\n{row}"), endpoint).ok(), Some(12345));
        assert!(listener_inode(&format!("header\n{row}\n{row}"), endpoint).is_err());
        assert!(listener_inode("header\n0: 00000000:C384 00000000:0000 0A 0:0 00:0 0 1000 0 12345", endpoint).is_err());
        assert!(listener_inode("header", endpoint).is_err());
    }
    #[test]
    fn privilege_state_must_be_complete() {
        let status = "Uid:\t1000 1000 1000 1000\nGid:\t1001 1001 1001 1001\nGroups:\nNoNewPrivs:\t1\nCapInh:\t0\nCapPrm:\t0\nCapEff:\t0\nCapBnd:\t0\nCapAmb:\t0\n";
        assert!(reduced(status, 1000, 1001));
        assert!(!reduced(status, 0, 1001));
        assert!(!reduced(&status.replace("CapEff:\t0", "CapEff:\t1"), 1000, 1001));
        assert!(!reduced(&status.replace("NoNewPrivs:\t1", ""), 1000, 1001));
    }
}
