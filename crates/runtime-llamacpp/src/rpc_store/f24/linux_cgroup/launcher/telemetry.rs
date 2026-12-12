//! Local kernel observations for the exact owned runtime process and cgroup.
//! These are not model readiness, quality, GPU, TTFT or remote attestations.
use super::*;
use std::collections::BTreeMap;

const PROC_LIMIT: usize = 64 * 1024;

/// Kernel counters only. cgroup memory includes charged page cache, not
/// per-device VRAM or the experiment's peak incremental weight allocation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Counters {
    pub memory_current_bytes: u64,
    pub memory_peak_bytes: Option<u64>,
    pub cpu_usage_micros: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sample {
    participant: Participant,
    process: [u8; 32],
    observed_at: u64,
    counters: Counters,
}
impl Sample {
    pub fn participant(&self) -> Participant { self.participant }
    /// Stable identity of this run, process birth, cgroup and reviewed binary.
    pub fn process_evidence(&self) -> [u8; 32] { self.process }
    pub fn observed_at(&self) -> u64 { self.observed_at }
    pub fn counters(&self) -> Counters { self.counters }

    pub fn follows(&self, previous: &Self) -> bool {
        self.participant == previous.participant && self.process == previous.process
            && self.observed_at >= previous.observed_at
            && self.counters.cpu_usage_micros >= previous.counters.cpu_usage_micros
            && match (previous.counters.memory_peak_bytes, self.counters.memory_peak_bytes) {
                (Some(a), Some(b)) => b >= a,
                (None, _) => true,
                (Some(_), None) => false,
            }
    }
}

fn fields(text: &str) -> Result<BTreeMap<&str, &str>, Error> {
    let mut fields = BTreeMap::new();
    for line in text.lines() {
        let (key, value) = line.split_once(':').ok_or(Error::Invalid)?;
        if fields.insert(key, value.trim()).is_some() { return Err(Error::Invalid); }
    }
    Ok(fields)
}

fn reduced_privileges(text: &str, uid: u32, gid: u32) -> Result<(), Error> {
    let f = fields(text)?;
    let ids = |key: &str, expected: u32| -> bool {
        f.get(key).is_some_and(|s| {
            let ids: Vec<_> = s.split_whitespace().collect();
            ids.len() == 4 && ids.iter().all(|v| v.parse::<u32>() == Ok(expected))
        })
    };
    if uid == 0 || gid == 0 || !ids("Uid", uid) || !ids("Gid", gid)
        || f.get("Groups") != Some(&"")
        || f.get("NoNewPrivs") != Some(&"1")
        || !["CapInh", "CapPrm", "CapEff", "CapBnd", "CapAmb"].into_iter().all(|k|
            f.get(k).is_some_and(|s| u64::from_str_radix(s, 16) == Ok(0)))
    { return Err(Error::Invalid); }
    Ok(())
}

fn process_birth(text: &str, pid: u32) -> Result<u64, Error> {
    // comm can contain spaces and closing parentheses. Use the final ')'
    // and field 22 (starttime); never identify a process by its name.
    let (head, tail) = text.rsplit_once(')').ok_or(Error::Invalid)?;
    if head.split_once(" (").and_then(|(p, _)| p.parse::<u32>().ok()) != Some(pid) {
        return Err(Error::Invalid);
    }
    let mut parts = tail.split_whitespace();
    let state = parts.next().ok_or(Error::Invalid)?;
    if !matches!(state, "R" | "S" | "D" | "T" | "t" | "I") { return Err(Error::Unresolved); }
    let start = parts.nth(18).and_then(|n| n.parse::<u64>().ok()).ok_or(Error::Invalid)?;
    if start == 0 { return Err(Error::Invalid); }
    Ok(start)
}

fn number(text: &str) -> Result<u64, Error> {
    text.trim().parse::<u64>().map_err(|_| Error::Invalid)
}
fn cpu_usage(text: &str) -> Result<u64, Error> {
    let mut seen = std::collections::BTreeSet::new();
    let mut usage = None;
    for line in text.lines() {
        let mut p = line.split_whitespace();
        let key = p.next().ok_or(Error::Invalid)?;
        let value = number(p.next().ok_or(Error::Invalid)?)?;
        if p.next().is_some() || !seen.insert(key) { return Err(Error::Invalid); }
        if key == "usage_usec" { usage = Some(value); }
    }
    usage.ok_or(Error::Invalid)
}

fn counters(group: &Path) -> Result<Counters, Error> {
    let current = number(&small_text(&group.join("memory.current"), 128)?)?;
    let peak = match small_text(&group.join("memory.peak"), 128) {
        Ok(v) => Some(number(&v)?),
        Err(Error::Io(e)) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(e),
    };
    // These are independently sampled; a concurrent allocation may cause
    // current to exceed an earlier peak. Never manufacture a peak value.
    if peak.is_some_and(|p| p < current) { return Err(Error::Unresolved); }
    let usage = cpu_usage(&small_text(&group.join("cpu.stat"), 4096)?)?;
    Ok(Counters { memory_current_bytes: current, memory_peak_bytes: peak,
        cpu_usage_micros: usage })
}

fn same_executable(proc: &Path, runtime: &Executable) -> Result<bool, Error> {
    let actual = fs::read_link(proc.join("exe"))?;
    if actual != runtime.path { return Ok(false); }
    let expected = fs::metadata(&runtime.path)?;
    let running = fs::metadata(proc.join("exe"))?;
    Ok(expected.dev() == running.dev() && expected.ino() == running.ino())
}

impl Launcher {
    /// Sample only the unreaped child that this fresh launcher spawned.
    /// No arbitrary PID or paths are accepted. None means no confirmed
    /// runtime identity yet (helper/setpriv transition or exited child).
    /// The caller must separately authenticate application-level readiness.
    pub fn sample(&self, child: &mut Child, now: u64) -> Result<Option<Sample>, Error> {
        if self.child_pid != Some(child.id()) || now == 0
            || now >= self.participant().expires_at { return Err(Error::Invalid); }
        if child.try_wait()?.is_some() { return Ok(None); }
        let s = state(&self.dir, self.participant().fence.run)?;
        if s.fenced.is_some() || s.absent.is_some() { return Err(Error::Unresolved); }
        let l = load(&self.dir, &self.bound)?;
        if l.stopped || !l.issued { return Err(Error::Unresolved); }
        if !l.entered { return Ok(None); }
        let group = checked_group(&self.root, &self.bound)?;
        check_group_permissions(&group)?;
        ram::verify_live(&self.dir, &group, &l.plan)?;
        let pid = child.id();
        let proc = Path::new("/proc").join(pid.to_string());
        if !same_executable(&proc, &l.plan.review.runtime)? { return Ok(None); }
        let born = process_birth(&small_text(&proc.join("stat"), PROC_LIMIT)?, pid)?;
        reduced_privileges(&small_text(&proc.join("status"), PROC_LIMIT)?,
            l.plan.review.uid, l.plan.review.gid)?;
        let relative = group.strip_prefix(MOUNT).map_err(|_| Error::Invalid)?;
        let expected = format!("0::/{}", relative.to_str().ok_or(Error::Invalid)?);
        if small_text(&proc.join("cgroup"), PROC_LIMIT)?.trim() != expected
            || !populated(&small_text(&group.join("cgroup.events"), 4096)?)?
        { return Err(Error::Invalid); }
        let measured = counters(&group)?;
        if l.plan.ram_limit.is_some_and(|limit| measured.memory_current_bytes > limit) {
            return Err(Error::Unresolved);
        }
        if child.try_wait()?.is_some()
            || process_birth(&small_text(&proc.join("stat"), PROC_LIMIT)?, pid)? != born
            || !same_executable(&proc, &l.plan.review.runtime)?
            || small_text(&proc.join("cgroup"), PROC_LIMIT)?.trim() != expected
        { return Err(Error::Unresolved); }
        reduced_privileges(&small_text(&proc.join("status"), PROC_LIMIT)?,
            l.plan.review.uid, l.plan.review.gid)?;
        let process = hash(&("f24-local-runtime-v1", &self.bound, pid, born,
            l.plan.review.runtime.sha256, l.plan.review.uid, l.plan.review.gid))?;
        Ok(Some(Sample { participant: self.participant(), process, observed_at: now,
            counters: measured }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn status_requires_all_ids_caps_and_no_new_privileges() {
        let status = "Uid:\t1000 1000 1000 1000\nGid:\t1001 1001 1001 1001\nGroups:\nNoNewPrivs:\t1\nCapInh:\t0\nCapPrm:\t0\nCapEff:\t0\nCapBnd:\t0\nCapAmb:\t0\n";
        assert!(reduced_privileges(status, 1000, 1001).is_ok());
        for bad in [status.replace("CapEff:\t0", "CapEff:\t1"),
            status.replace("NoNewPrivs:\t1", "NoNewPrivs:\t0"),
            status.replace("Groups:", "Groups: 5"),
            status.replace("1000 1000 1000 1000", "1000 1000 0 1000"),
            status.replace("CapAmb:\t0", "Unused:\t0")] {
            assert!(reduced_privileges(&bad, 1000, 1001).is_err());
        }
    }
    #[test]
    fn process_birth_and_cpu_counter_are_strict() {
        let stat = format!("42 (name with ) spaces) S {} 1234 0", vec!["0"; 18].join(" "));
        assert!(matches!(process_birth(&stat, 42), Ok(1234)));
        assert!(process_birth(&stat, 43).is_err());
        assert!(process_birth(&stat.replace(") S ", ") Z "), 42).is_err());
        assert!(matches!(cpu_usage("usage_usec 12\nuser_usec 10\n"), Ok(12)));
        assert!(cpu_usage("usage_usec 12\nusage_usec 13").is_err());
        assert!(cpu_usage("user_usec 10").is_err());
        assert!(cpu_usage("usage_usec 12 extra").is_err());
    }
}
