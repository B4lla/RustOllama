use ai_node_agent::{inventory::*, supervisor::*};

#[test]
fn memory_units_and_unknown() {
    assert_eq!(
        parse_meminfo("MemTotal: 1024 kB\nMemAvailable: 512 kB\n"),
        Some(Memory {
            visible_bytes: 1048576,
            available_bytes: 524288
        })
    );
    assert_eq!(parse_meminfo("MemTotal: 1024 kB\nMemFree: 512 kB"), None);
}
#[test]
fn malformed_memory_is_rejected() {
    for input in [
        "MemTotal: 1 MB\nMemAvailable: 1 kB",
        "MemTotal: 1 kB\nMemAvailable: 2 kB",
        "MemTotal: 1 kB\nMemTotal: 1 kB\nMemAvailable: 1 kB",
        "MemTotal: 18446744073709551615 kB\nMemAvailable: 0 kB",
    ] {
        assert_eq!(parse_meminfo(input), None);
    }
}
#[test]
fn limits_distinguish_zero_unlimited_and_unknown() {
    assert_eq!(parse_limit("max\n"), Some(Limit::Unlimited));
    assert_eq!(parse_limit("0"), Some(Limit::Bytes(0)));
    assert_eq!(parse_limit("-1"), None);
    assert_eq!(parse_limit(""), None);
}
#[test]
fn ancestor_usage_can_be_more_restrictive_than_child() {
    assert_eq!(
        cgroup_memory(&[(Limit::Bytes(100), 99), (Limit::Bytes(50), 20)]),
        Some(CgroupMemory {
            visible_limit: Limit::Bytes(50),
            visible_headroom_bytes: Some(1)
        })
    );
}
#[test]
fn no_negative_or_invented_headroom() {
    assert_eq!(
        cgroup_memory(&[(Limit::Bytes(100), 101)]).and_then(|m| m.visible_headroom_bytes),
        Some(0)
    );
    assert_eq!(
        cgroup_memory(&[(Limit::Unlimited, 1)]).and_then(|m| m.visible_headroom_bytes),
        None
    );
    assert_eq!(cgroup_memory(&[]), None);
}
fn device(id: &str, pool: MemoryPool, bytes: Option<u64>) -> Accelerator {
    Accelerator {
        stable_id: id.into(),
        kind: AcceleratorKind::Gpu,
        pool,
        reported_bytes: bytes,
    }
}
#[test]
fn shared_memory_is_not_extra_ram() {
    assert_eq!(
        dedicated_bytes(&[
            device("gpu", MemoryPool::Dedicated, Some(12)),
            device("igpu", MemoryPool::HostShared, Some(8))
        ]),
        Some(12)
    );
}
#[test]
fn unknown_or_duplicate_devices_do_not_advertise_memory() {
    let gpu = device("gpu", MemoryPool::Dedicated, Some(12));
    assert_eq!(dedicated_bytes(&[gpu.clone(), gpu]), None);
    assert_eq!(
        dedicated_bytes(&[device("?", MemoryPool::Unknown, Some(4))]),
        None
    );
    assert_eq!(
        dedicated_bytes(&[device("gpu", MemoryPool::Dedicated, None)]),
        None
    );
    assert_eq!(
        dedicated_bytes(&[
            device("a", MemoryPool::Dedicated, Some(u64::MAX)),
            device("b", MemoryPool::Dedicated, Some(1))
        ]),
        None
    );
}
fn lease(generation: u64, expires_at: u64) -> Lease {
    Lease {
        generation,
        expires_at,
    }
}
#[test]
fn start_requires_fresh_lease_and_idle() -> Result<(), Error> {
    let mut s = Supervisor::default();
    s.tick(10)?;
    assert_eq!(s.start(lease(1, 10)), Err(Error::Expired));
    s.start(lease(1, 20))?;
    assert_eq!(s.start(lease(2, 20)), Err(Error::Busy));
    assert_eq!(s.started(2), Err(Error::InvalidState));
    s.started(1)?;
    assert_eq!(s.state(), State::Running(lease(1, 20)));
    Ok(())
}
#[test]
fn expiry_during_start_blocks_late_ack() -> Result<(), Error> {
    let mut s = Supervisor::default();
    s.start(lease(1, 10))?;
    assert_eq!(s.tick(10)?, Some(1));
    assert_eq!(s.started(1), Err(Error::InvalidState));
    assert_eq!(s.renew(lease(1, 30)), Err(Error::InvalidState));
    assert_eq!(s.start(lease(2, 30)), Err(Error::Busy));
    s.confirmed_absent(1)?;
    assert_eq!(s.start(lease(1, 30)), Err(Error::Stale));
    s.start(lease(2, 30))?;
    Ok(())
}
#[test]
fn renewal_and_clock_regression() -> Result<(), Error> {
    let mut s = Supervisor::default();
    s.tick(5)?;
    s.start(lease(1, 10))?;
    assert_eq!(s.renew(lease(2, 20)), Err(Error::Stale));
    assert_eq!(s.renew(lease(1, 9)), Err(Error::Expired));
    s.renew(lease(1, 20))?;
    assert_eq!(s.tick(4), Err(Error::Clock));
    assert_eq!(s.tick(10)?, None);
    assert_eq!(s.tick(20)?, Some(1));
    Ok(())
}
#[test]
fn uncertain_process_requires_exact_reconciliation() -> Result<(), Error> {
    let mut s = Supervisor::default();
    s.start(lease(1, 10))?;
    s.started(1)?;
    s.lost(1)?;
    assert_eq!(s.state(), State::Uncertain(1));
    assert_eq!(s.confirmed_absent(2), Err(Error::InvalidState));
    assert_eq!(s.start(lease(2, 30)), Err(Error::Busy));
    s.confirmed_absent(1)?;
    assert_eq!(s.state(), State::Idle);
    Ok(())
}
#[test]
fn stop_intent_is_not_confirmation() -> Result<(), Error> {
    let mut s = Supervisor::default();
    s.start(lease(1, 10))?;
    assert_eq!(s.confirmed_absent(1), Err(Error::InvalidState));
    s.stop(1)?;
    s.stop(1)?;
    assert_eq!(s.state(), State::Stopping(1));
    s.confirmed_absent(1)?;
    assert_eq!(s.state(), State::Idle);
    Ok(())
}
