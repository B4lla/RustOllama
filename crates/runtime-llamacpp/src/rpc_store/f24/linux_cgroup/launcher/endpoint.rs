//! Kernel-bound, asynchronous loopback probe for the owned local runtime.
//! This is an explicit host operation; no automatic health polling, warmup
//! or retry. A socket observation is not remote attestation, a proof of
//! loaded GGUF bytes, or protection against a malicious privileged host.
use super::*;
use super::telemetry::Sample;
use crate::inference_probe::{Endpoint, Measurement, Readiness};
use std::time::Duration;

const MAX_NET: usize = 2 * 1024 * 1024;
const MAX_FDS: usize = 8192;

fn listeners(text: &str, port: u16, ipv6: bool) -> Result<Option<u64>, Error> {
    let mut lines = text.lines();
    let header = lines.next().ok_or(Error::Invalid)?;
    if !header.contains("local_address") || !header.contains("inode") {
        return Err(Error::Invalid);
    }
    let mut found = None;
    for line in lines {
        let fields: Vec<_> = line.split_whitespace().collect();
        if fields.len() < 10 { return Err(Error::Invalid); }
        let (addr, p) = fields[1].split_once(':').ok_or(Error::Invalid)?;
        let p = u16::from_str_radix(p, 16).map_err(|_| Error::Invalid)?;
        if p != port || fields[3] != "0A" { continue; }
        // Reject wildcard/foreign IPv4 or any IPv6 listener on this port,
        // even if an additional valid IPv4 listener also exists.
        if ipv6 || addr != "0100007F" || found.is_some() {
            return Err(Error::Invalid);
        }
        let inode: u64 = fields[9].parse().map_err(|_| Error::Invalid)?;
        if inode == 0 { return Err(Error::Invalid); }
        found = Some(inode);
    }
    Ok(found)
}

fn owned_listener(pid: u32, port: u16) -> Result<Option<u64>, Error> {
    let proc = Path::new("/proc").join(pid.to_string());
    let local_ns = fs::metadata("/proc/self/ns/net")?;
    let child_ns = fs::metadata(proc.join("ns/net"))?;
    if local_ns.dev() != child_ns.dev() || local_ns.ino() != child_ns.ino() {
        return Err(Error::Invalid);
    }
    // The local HTTP client runs in the current network namespace.
    let inode = listeners(&small_text(&proc.join("net/tcp"), MAX_NET)?, port, false)?;
    match small_text(&proc.join("net/tcp6"), MAX_NET) {
        Ok(v) => { listeners(&v, port, true)?; }
        Err(Error::Io(e)) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    let Some(inode) = inode else { return Ok(None); };
    let expected = format!("socket:[{inode}]");
    let mut owned = false;
    for (index, fd) in fs::read_dir(proc.join("fd"))?.enumerate() {
        if index >= MAX_FDS { return Err(Error::Limit); }
        let fd = fd?;
        match fs::read_link(fd.path()) {
            Ok(path) if path.as_os_str() == std::ffi::OsStr::new(&expected) => owned = true,
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
    }
    if !owned { return Err(Error::Invalid); }
    // Recheck the namespace listener after fd enumeration. Never infer
    // ownership from a free port, process name, HTTP status or PID alone.
    if listeners(&small_text(&proc.join("net/tcp"), MAX_NET)?, port, false)? != Some(inode) {
        return Err(Error::Unresolved);
    }
    Ok(Some(inode))
}

/// Endpoint arguments must come from the already reviewed launch plan.
/// Only this explicit, unambiguous llama-server spelling is supported.
/// Broader runtime CLI syntax and config/env overrides remain unsupported.
fn endpoint_args<'a>(args: &'a [String], endpoint: &Endpoint) -> Result<&'a Path, Error> {
    let mut values = std::collections::BTreeMap::new();
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--host" | "--port" | "--alias" | "--api-key-file" => {
                let v = iter.next().ok_or(Error::Invalid)?;
                if v.starts_with('-') || values.insert(arg.as_str(), v.as_str()).is_some() {
                    return Err(Error::Invalid);
                }
            }
            "--api-key" | "--config" | "-a" => return Err(Error::Invalid),
            s if s.starts_with("--host=") || s.starts_with("--port=")
                || s.starts_with("--alias=") || s.starts_with("--api-key")
                || s.starts_with("--config=") => return Err(Error::Invalid),
            _ => {}
        }
    }
    if values.get("--host") != Some(&"127.0.0.1")
        || values.get("--port").and_then(|v| v.parse::<u16>().ok()) != Some(endpoint.port())
        || values.get("--alias") != Some(&endpoint.alias())
        || !values.get("--api-key-file").is_some_and(|p| Path::new(p).is_absolute())
    { return Err(Error::Invalid); }
    values.get("--api-key-file").map(|v| Path::new(*v)).ok_or(Error::Invalid)
}

/// The dedicated runtime group may read exactly this root-owned key; no
/// write permission, symlink, hard link or world-readable key is accepted.
/// Trusted root is assumed. The operator provisions the key before launch;
/// this probe never changes permissions or writes secrets.
fn verify_key_file(path: &Path, gid: u32, endpoint: &Endpoint) -> Result<(), Error> {
    if path.canonicalize()? != path { return Err(Error::Invalid); }
    let parent = path.parent().ok_or(Error::Invalid)?;
    trusted_tree(parent, true)?;
    let named = fs::symlink_metadata(path)?;
    if !named.is_file() || named.uid() != 0 || named.gid() != gid
        || named.mode() & 0o7777 != 0o640 || named.nlink() != 1
        || !matches!(named.len(), 64 | 65) {
        return Err(Error::Invalid);
    }
    let mut file = File::open(path)?;
    let opened = file.metadata()?;
    if opened.dev() != named.dev() || opened.ino() != named.ino()
        || opened.len() != named.len() || opened.mode() != named.mode() {
        return Err(Error::Invalid);
    }
    let mut key = Vec::new();
    (&mut file).take(66).read_to_end(&mut key)?;
    let matched = endpoint.matches_key(key.strip_suffix(b"\n").unwrap_or(&key));
    key.fill(0);
    if !matched { return Err(Error::Invalid); }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReadyEvidence {
    sample: Sample,
    listener: u64,
    endpoint: [u8; 32],
}
impl ReadyEvidence {
    pub fn sample(&self) -> Sample { self.sample }
    pub fn endpoint_evidence(&self) -> [u8; 32] { self.endpoint }
    pub(crate) fn follows(&self, prior: &Self) -> bool {
        self.endpoint == prior.endpoint && self.listener == prior.listener
            && self.sample.follows(&prior.sample)
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InferenceEvidence {
    before: Sample,
    after: Sample,
    endpoint: [u8; 32],
    measurement: Measurement,
}
impl InferenceEvidence {
    pub fn before(&self) -> Sample { self.before }
    pub fn after(&self) -> Sample { self.after }
    pub fn endpoint_evidence(&self) -> [u8; 32] { self.endpoint }
    pub fn measurement(&self) -> Measurement { self.measurement }
    pub(crate) fn from_snapshots(before: ReadyEvidence, after: ReadyEvidence, measurement: Measurement)
        -> Result<Self, Error>
    {
        if !after.follows(&before) || measurement.complete_usage().is_none()
            || measurement.first_text_micros.is_none() {
            return Err(Error::Invalid);
        }
        Ok(Self { before: before.sample, after: after.sample,
            endpoint: after.endpoint, measurement })
    }
}

impl Launcher {
    pub(crate) fn endpoint_snapshot(&self, child: &mut Child, endpoint: &Endpoint, now: u64)
        -> Result<Option<ReadyEvidence>, Error>
    {
        let Some(sample) = self.sample(child, now)? else { return Ok(None); };
        let launch = load(&self.dir, &self.bound)?;
        let model = launch.plan.model.as_ref().ok_or(Error::Unresolved)?;
        model.check_file()?;
        if !model.mapped_by(child.id())? { return Ok(None); }
        let key = endpoint_args(&launch.plan.review.args, endpoint)?;
        verify_key_file(key, launch.plan.review.gid, endpoint)?;
        let Some(listener) = owned_listener(child.id(), endpoint.port())? else { return Ok(None); };
        let Some(after) = self.sample(child, now)? else { return Err(Error::Unresolved); };
        if !after.follows(&sample) { return Err(Error::Invalid); }
        model.check_file()?;
        if !model.mapped_by(child.id())? { return Err(Error::Unresolved); }
        let evidence = hash(&("f24-loopback-listener-v2", sample.process_evidence(),
            model, listener, endpoint.port(), endpoint.alias()))?;
        Ok(Some(ReadyEvidence { sample: after, listener, endpoint: evidence }))
    }

    /// One health/auth/model-list probe, bounded by the caller's approved
    /// host clock and participant expiry. Both endpoints of the observation
    /// must match the same owned runtime and listener. No model tokens are
    /// generated for readiness (the unauthenticated route must reject).
    pub async fn probe_model(&self, child: &mut Child, endpoint: &Endpoint,
        clock: &mut impl FnMut() -> u64, budget: Duration)
        -> Result<Option<ReadyEvidence>, Error>
    {
        if budget.is_zero() || budget > Duration::from_secs(10) { return Err(Error::Invalid); }
        let Some(before) = self.endpoint_snapshot(child, endpoint, clock())? else { return Ok(None); };
        let readiness = tokio::time::timeout(budget, endpoint.ready_once()).await
            .map_err(|_| Error::Unresolved)??;
        let after = self.endpoint_snapshot(child, endpoint, clock())?.ok_or(Error::Unresolved)?;
        if !after.follows(&before) {
            return Err(Error::Invalid);
        }
        Ok((readiness == Readiness::Ready).then_some(after))
    }

    /// Host must authorize the actual canonical workload, expiry, prompt and
    /// output budget before this call, and authenticate results afterward.
    /// No automatic F24 result construction: HTTP usage and first-text are
    /// not effective distributed placement, quality or exact TTFT evidence.
    pub async fn measure_model(&self, child: &mut Child, endpoint: &Endpoint,
        ready: &ReadyEvidence, prompt: &str, max_output: u32, budget: Duration,
        clock: &mut impl FnMut() -> u64, emit: impl FnMut(ai_runtime::StreamEvent) -> io::Result<()>)
        -> Result<InferenceEvidence, Error>
    {
        let before = self.endpoint_snapshot(child, endpoint, clock())?.ok_or(Error::Unresolved)?;
        if ready.endpoint != before.endpoint || ready.listener != before.listener
            || !before.sample.follows(&ready.sample) {
            return Err(Error::Invalid);
        }
        let measurement = endpoint.generate(prompt, max_output, budget, emit).await?;
        let after = self.endpoint_snapshot(child, endpoint, clock())?.ok_or(Error::Unresolved)?;
        InferenceEvidence::from_snapshots(before, after, measurement)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const HEADER: &str = "sl local_address rem_address st tx_queue rx_queue tr tm->when retrnsmt uid timeout inode";
    fn row(addr: &str, port: &str, state: &str, inode: u64) -> String {
        format!("0: {addr}:{port} 00000000:0000 {state} 0:0 00:0 0 1000 0 {inode}")
    }
    #[test]
    fn exact_loopback_listener_rejects_wildcards_duplicates_and_ipv6() {
        let line = row("0100007F", "1F90", "0A", 17);
        let text = format!("{HEADER}\n{line}");
        assert!(matches!(listeners(&text, 8080, false), Ok(Some(17))));
        assert!(matches!(listeners(&text, 8081, false), Ok(None)));
        for addr in ["00000000", "0200007F", "0101A8C0"] {
            assert!(listeners(&format!("{HEADER}\n{}", row(addr,"1F90","0A",17)),8080,false).is_err());
        }
        assert!(listeners(&format!("{text}\n{line}"),8080,false).is_err());
        assert!(listeners(&text,8080,true).is_err());
        assert!(matches!(listeners(&text.replace(" 0A ", " 01 "),8080,false), Ok(None)));
    }
    #[test]
    fn endpoint_flags_must_match_reviewed_launch() -> Result<(), String> {
        let e = Endpoint::new(8080,"lab-local","ab".repeat(32)).map_err(|e|e.to_string())?;
        let args = ["--host","127.0.0.1","--port","8080","--alias","lab-local","--api-key-file","/reviewed/key"];
        let mut a: Vec<_> = args.iter().map(|s|s.to_string()).collect();
        assert!(matches!(endpoint_args(&a,&e), Ok(path) if path == Path::new("/reviewed/key")));
        assert!(e.matches_key("ab".repeat(32).as_bytes()));
        assert!(!e.matches_key("ac".repeat(32).as_bytes()));
        assert!(!e.matches_key(b""));
        a.push("--port".into()); a.push("8081".into());
        assert!(endpoint_args(&a,&e).is_err());
        a.truncate(args.len());
        a[1] = "0.0.0.0".into();
        assert!(endpoint_args(&a,&e).is_err());
        Ok(())
    }
}
