//! Conservative CPU-only Linux cgroup memory ceiling. This is not a
//! guarantee that host RAM is available or pinned. F21 owns accounting;
//! the local backend must separately authorize the reservation and host
//! headroom, including runtime overhead and charged file cache.
use super::*;
use ai_performance::planning::{ActiveAllocation, PoolKind};

pub(super) const APPLIED: &str = "f24-launch-ram.json";

pub(crate) fn cpu_only(plan: &ReviewedPlan) -> bool {
    let node = plan.expected().coordinator;
    let mut devices = plan.expected().devices.iter().filter(|d| d.node == node);
    devices.next().is_some_and(|d| d.backend == crate::distributed::Backend::Cpu)
        && devices.all(|d| d.backend == crate::distributed::Backend::Cpu)
}

pub(crate) fn approved_budget(plan: &ReviewedPlan, allocation: &ActiveAllocation<'_>)
    -> Result<u64, Error>
{
    if !cpu_only(plan) || allocation.job() != plan.id().job { return Err(Error::Invalid); }
    let node = plan.expected().coordinator;
    let requested = plan.allocations().iter().find(|a| a.node == node).ok_or(Error::Invalid)?;
    let [(pool, bytes)] = requested.pools.as_slice() else { return Err(Error::Invalid); };
    if *bytes == 0 || allocation.pool_kind(*pool) != Some(PoolKind::HostRam) {
        return Err(Error::Invalid);
    }
    let mut actual = allocation.pools().filter(|(n, _, _)| *n == node);
    if actual.next() != Some((node, *pool, *bytes)) || actual.next().is_some() {
        return Err(Error::Invalid);
    }
    Ok(*bytes)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Applied { version: u16, plan: [u8; 32], bytes: u64, swap_bytes: u64, oom_group: bool }
impl Applied {
    fn valid(&self, plan: &Plan) -> Result<bool, Error> {
        Ok(self.version == 1 && self.plan == hash(plan)? && self.bytes > 0
            && plan.ram_limit.is_some_and(|n| self.bytes <= n)
            && self.swap_bytes == 0 && self.oom_group)
    }
}

fn applied(dir: &Path, plan: &Plan) -> Result<Option<Applied>, Error> {
    let r: Option<Applied> = read(dir, APPLIED)?;
    if let Some(r) = r {
        if !r.valid(plan)? { return Err(Error::Invalid); }
    }
    Ok(r)
}
pub(super) fn check_records(dir: &Path, plan: &Plan, require_applied: bool)
    -> Result<(), Error> {
    if plan.ram_limit == Some(0) { return Err(Error::Invalid); }
    let r = applied(dir, plan)?;
    if require_applied && plan.ram_limit.is_some() && r.is_none() {
        return Err(Error::Unresolved);
    }
    Ok(())
}
fn control(group: &Path, name: &str) -> Result<PathBuf, Error> {
    let p = group.join(name);
    let m = fs::symlink_metadata(&p)?;
    if !m.is_file() || m.uid() != 0 || m.mode() & 0o022 != 0 {
        return Err(Error::Invalid);
    }
    Ok(p)
}
fn set(group: &Path, name: &str, value: &str) -> Result<(), Error> {
    OpenOptions::new().write(true).open(control(group, name)?)?.write_all(value.as_bytes())?;
    Ok(())
}
fn get(group: &Path, name: &str) -> Result<u64, Error> {
    small_text(&control(group, name)?, 128)?.trim().parse().map_err(|_| Error::Invalid)
}
fn no_oom(text: &str) -> Result<(), Error> {
    let mut values = std::collections::BTreeMap::new();
    for line in text.lines() {
        let mut p = line.split_whitespace();
        let k = p.next().ok_or(Error::Invalid)?;
        let v = p.next().and_then(|v| v.parse::<u64>().ok()).ok_or(Error::Invalid)?;
        if p.next().is_some() || values.insert(k, v).is_some() { return Err(Error::Invalid); }
    }
    for k in ["oom", "oom_kill"] {
        match values.get(k) {
            Some(0) => {},
            Some(_) => return Err(Error::Unresolved),
            None => return Err(Error::Invalid),
        }
    }
    if values.get("oom_group_kill").is_some_and(|v| *v != 0) { return Err(Error::Unresolved); }
    Ok(())
}

pub(super) fn apply(dir: &Path, group: &Path, plan: &Plan) -> Result<(), Error> {
    let Some(cap) = plan.ram_limit else { return Ok(()); };
    if populated(&small_text(&group.join("cgroup.events"), 4096)?)? || cap == 0 {
        return Err(Error::Unresolved);
    }
    // Controller availability is an operator prerequisite. Never enable it,
    // modify ancestor quotas or disable swap for unrelated host processes.
    for name in ["memory.max", "memory.swap.max", "memory.oom.group", "memory.events"] {
        control(group, name)?;
    }
    set(group, "memory.max", &cap.to_string())?;
    set(group, "memory.swap.max", "0")?;
    set(group, "memory.oom.group", "1")?;
    let r = Applied { version: 1, plan: hash(plan)?, bytes: get(group, "memory.max")?,
        swap_bytes: get(group, "memory.swap.max")?, oom_group: get(group, "memory.oom.group")? == 1 };
    // Kernel page rounding may lower the limit; never accept a larger one
    // or an unlimited value ("max" fails the numeric parser).
    if !r.valid(plan)? { return Err(Error::Invalid); }
    no_oom(&small_text(&control(group, "memory.events")?, 4096)?)?;
    write(dir, APPLIED, &r)?;
    Ok(())
}
pub(super) fn verify_live(dir: &Path, group: &Path, plan: &Plan) -> Result<(), Error> {
    check_records(dir, plan, true)?;
    let Some(r) = applied(dir, plan)? else { return Ok(()); };
    if get(group, "memory.max")? != r.bytes || get(group, "memory.swap.max")? != 0
        || get(group, "memory.oom.group")? != 1 || get(group, "memory.current")? > r.bytes {
        return Err(Error::Unresolved);
    }
    no_oom(&small_text(&control(group, "memory.events")?, 4096)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn memory_events_never_interpret_missing_or_oom_as_available() {
        assert!(no_oom("low 0\nhigh 0\nmax 0\noom 0\noom_kill 0\n").is_ok());
        for bad in ["oom 0", "oom 1\noom_kill 0", "oom 0\noom_kill 1",
            "oom 0\noom_kill 0\noom_group_kill 1", "oom 0\noom 0\noom_kill 0"] {
            assert!(no_oom(bad).is_err());
        }
    }
}
