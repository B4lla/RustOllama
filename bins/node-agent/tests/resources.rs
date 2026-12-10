#![allow(clippy::unwrap_used)]
use ai_node_agent::{
    inventory::{Limit, Memory},
    resources::*,
};
#[test]
fn quota_ratio_not_raw_quota() {
    let a = cpu_max("200000 100000").unwrap();
    let b = cpu_max("100000 1000000").unwrap();
    assert_eq!(effective_cpu_limit(&[a, b, CpuLimit::Unlimited]), Some(b));
}
#[test]
fn quota_invalid_and_unknown() {
    assert_eq!(cpu_max("0 10"), None);
    assert_eq!(cpu_max("max 0"), None);
    assert_eq!(cpu_max("max 100 1"), None);
    assert_eq!(effective_cpu_limit(&[]), None);
    assert_eq!(cpu_max("max 100"), Some(CpuLimit::Unlimited));
}
#[test]
fn cpuset_disjoint_ranges() {
    assert_eq!(cpuset_count("0-3,8,10-11\n"), Some(7));
    assert_eq!(cpuset_count("0-3,3"), None);
    assert_eq!(cpuset_count("4-2"), None);
    assert_eq!(cpuset_count(""), None);
}
#[test]
fn memory_limits_independent() {
    let l = memory_limits(&[
        MemoryLevel {
            hard: Limit::Bytes(100),
            high: Limit::Bytes(90),
            current: 20,
        },
        MemoryLevel {
            hard: Limit::Bytes(150),
            high: Limit::Bytes(120),
            current: 110,
        },
    ])
    .unwrap();
    assert_eq!(l.hard, Limit::Bytes(100));
    assert_eq!(l.hard_headroom, Some(40));
    assert_eq!(l.high_headroom, Some(10));
    assert_eq!(
        headroom(
            Some(Memory {
                visible_bytes: 500,
                available_bytes: 200
            }),
            Some(l),
            4
        )
        .unwrap()
        .after_explicit_reserve,
        6
    );
}
#[test]
fn memory_unknown_and_pressure() {
    assert_eq!(
        headroom(
            Some(Memory {
                visible_bytes: 500,
                available_bytes: 200
            }),
            None,
            0
        ),
        None
    );
    let l = memory_limits(&[MemoryLevel {
        hard: Limit::Bytes(100),
        high: Limit::Bytes(50),
        current: 120,
    }])
    .unwrap();
    assert_eq!(l.hard_headroom, Some(0));
    assert_eq!(l.high_headroom, Some(0));
}
#[test]
fn cpu_guest_not_double_counted() {
    let c = cpu_counters("cpu 10 20 30 40 50 60 70 80 9 10\ncpu0 1 2 3 4 5 6 7 8\n").unwrap();
    assert_eq!(c.total, 360);
    assert_eq!(c.idle_and_wait, 90);
    assert!(cpu_counters("cpu 1 2").is_none());
}
fn sample(epoch: u64, ms: u64, total: u64, idle: u64, rx: u64) -> Sample {
    Sample {
        epoch,
        elapsed_ms: ms,
        cpu: Some(CpuCounters {
            total,
            idle_and_wait: idle,
        }),
        network: Some(vec![NetworkCounters {
            interface: "eth0".into(),
            rx_bytes: rx,
            tx_bytes: rx,
        }]),
    }
}
#[test]
fn rates_use_measured_interval() {
    let d = delta(&sample(1, 100, 100, 50, 100), &sample(1, 600, 200, 75, 600)).unwrap();
    assert_eq!(d.cpu_busy_basis_points, Some(7500));
    assert_eq!(d.interfaces.unwrap()[0].rx_bytes_per_second, 1000);
}
#[test]
fn reset_and_epoch_change_are_not_zero() {
    let a = sample(1, 100, 100, 50, 100);
    let b = sample(1, 200, 10, 5, 50);
    let d = delta(&a, &b).unwrap();
    assert_eq!(d.cpu_busy_basis_points, None);
    assert_eq!(d.interfaces, None);
    assert_eq!(delta(&a, &sample(2, 200, 200, 100, 200)), None);
    assert_eq!(delta(&a, &a), None);
}
#[test]
fn interface_changes_are_unknown() {
    let a = sample(1, 100, 100, 50, 100);
    let mut b = sample(1, 200, 200, 100, 200);
    b.network.as_mut().unwrap()[0].interface = "eth1".into();
    assert_eq!(delta(&a, &b).unwrap().interfaces, None);
}
#[test]
fn network_parse_exact_fields() {
    let s = "Inter-| Receive | Transmit\n face |bytes packets|bytes packets\n eth0: 12 0 0 0 0 0 0 0 34 0 0 0 0 0 0 0\n";
    let n = network_counters(s).unwrap();
    assert_eq!(n[0].rx_bytes, 12);
    assert_eq!(n[0].tx_bytes, 34);
    assert!(network_counters(&(s.to_owned() + "eth0: 1 2\n")).is_none());
}
