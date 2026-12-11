use ai_node_agent::control::*;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};

fn limits() -> Limits {
    Limits {
        peers: 3,
        pending: 2,
        routes_per_peer: 2,
        pairing_ttl: 10,
        heartbeat_ttl: 20,
        measurement_ttl: 8,
    }
}
fn peer() -> PeerId {
    [1; 32]
}
fn coordinator() -> Coordinator {
    Coordinator::new(limits()).unwrap_or_else(|e| panic!("{e:?}"))
}
fn beat(sequence: u64) -> Heartbeat {
    Heartbeat {
        sequence,
        metrics: None,
    }
}
fn pair(c: &mut Coordinator, id: PeerId) -> Session {
    let challenge = c.begin_pairing(id).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(c.confirm_pairing(challenge, id), Ok(()));
    c.open_session(id).unwrap_or_else(|e| panic!("{e:?}"))
}
fn online(c: &mut Coordinator) -> Session {
    let s = pair(c, peer());
    assert_eq!(c.heartbeat(s, beat(1)), Ok(()));
    s
}
fn endpoint(n: u8) -> Endpoint {
    Endpoint {
        interface: u64::from(n),
        source: IpAddr::V4(Ipv4Addr::new(192, 0, 2, 1)),
        destination: SocketAddr::from(([192, 0, 2, n], 1234)),
    }
}
fn link(rtt_micros: u64, outbound_bps: u64, inbound_bps: u64) -> LinkMetrics {
    LinkMetrics {
        rtt_micros,
        jitter_micros: None,
        loss_basis_points: None,
        outbound_bps,
        inbound_bps,
    }
}
fn route(c: &mut Coordinator, s: Session, n: u8, m: LinkMetrics) -> RouteId {
    let r = c
        .add_route(s, endpoint(n))
        .unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(c.record_measurement(s, r, 0, m, true), Ok(()));
    r
}
fn grant(c: &mut Coordinator, s: Session, r: RouteId) -> DataLease {
    c.grant_data(s, r, Objective::Model, 15)
        .unwrap_or_else(|e| panic!("{e:?}"))
}

#[test]
fn unpaired_and_wrong_fingerprint_denied() {
    let mut c = coordinator();
    assert_eq!(c.open_session(peer()), Err(Error::Unknown));
    let id = c.begin_pairing(peer()).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(c.confirm_pairing(id, [2; 32]), Err(Error::Denied));
    assert_eq!(c.confirm_pairing(id, peer()), Err(Error::Stale));
    assert_eq!(c.health(peer()), None);
}
#[test]
fn pairing_limits_expiry_and_clock() {
    let mut c = coordinator();
    let id = c.begin_pairing(peer()).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(c.begin_pairing(peer()), Err(Error::Denied));
    assert!(c.begin_pairing([2; 32]).is_ok());
    assert_eq!(c.begin_pairing([3; 32]), Err(Error::Limit));
    assert_eq!(c.tick(10), Ok(()));
    assert_eq!(c.tick(9), Err(Error::Clock));
    assert_eq!(c.confirm_pairing(id, peer()), Err(Error::Stale));
    assert!(c.begin_pairing(peer()).is_ok());
}
#[test]
fn first_heartbeat_and_replay_cannot_extend_ttl() {
    let mut c = coordinator();
    let s = pair(&mut c, peer());
    assert_eq!(c.health(peer()), Some(Health::AwaitingHeartbeat));
    assert_eq!(c.add_route(s, endpoint(2)), Err(Error::Offline));
    assert_eq!(c.heartbeat(s, beat(1)), Ok(()));
    assert_eq!(c.tick(19), Ok(()));
    assert_eq!(c.heartbeat(s, beat(1)), Err(Error::Stale));
    assert_eq!(c.tick(20), Ok(()));
    assert_eq!(c.health(peer()), Some(Health::Offline));
    assert_eq!(c.heartbeat(s, beat(2)), Err(Error::Offline));
}
#[test]
fn reconnect_fences_previous_session_and_routes() {
    let mut c = coordinator();
    let s = online(&mut c);
    let r = route(&mut c, s, 2, link(10, 100, 100));
    let next = c.open_session(peer()).unwrap_or_else(|e| panic!("{e:?}"));
    assert_ne!(s, next);
    assert_eq!(c.heartbeat(s, beat(2)), Err(Error::Stale));
    assert_eq!(c.heartbeat(next, beat(1)), Ok(()));
    assert_eq!(
        c.choose_route(next, Objective::Control, RoutePolicy::Manual(r)),
        Err(Error::Unknown)
    );
}
#[test]
fn metrics_missing_is_not_zero_and_invalid_sample_rejected() {
    let mut c = coordinator();
    let s = online(&mut c);
    assert_eq!(c.metrics(s), Ok(None));
    let mut m = Metrics {
        cpu_basis_points: Some(10_001),
        ram_installed_bytes: None,
        ram_available_bytes: Some(4096),
        ram_reservable_bytes: None,
        gpu_vram_bytes: None,
        uptime_seconds: None,
    };
    assert_eq!(
        c.heartbeat(
            s,
            Heartbeat {
                sequence: 2,
                metrics: Some(m)
            }
        ),
        Err(Error::Invalid)
    );
    m.cpu_basis_points = Some(0);
    assert_eq!(
        c.heartbeat(
            s,
            Heartbeat {
                sequence: 2,
                metrics: Some(m)
            }
        ),
        Ok(())
    );
    assert_eq!(c.metrics(s), Ok(Some(m)));
    assert_eq!(c.heartbeat(s, beat(3)), Ok(()));
    assert_eq!(c.metrics(s), Ok(None));
}
#[test]
fn objective_uses_measured_bidirectional_rate_and_manual_route() {
    let mut c = coordinator();
    let s = online(&mut c);
    let a = route(&mut c, s, 2, link(10, 900, 20));
    let b = route(&mut c, s, 3, link(30, 200, 200));
    assert_eq!(
        c.choose_route(s, Objective::Control, RoutePolicy::Auto)
            .map(|r| r.id),
        Ok(a)
    );
    assert_eq!(
        c.choose_route(s, Objective::Activations, RoutePolicy::Auto)
            .map(|r| r.id),
        Ok(b)
    );
    assert_eq!(
        c.choose_route(s, Objective::Model, RoutePolicy::Manual(a))
            .map(|r| r.id),
        Ok(a)
    );
    assert_eq!(c.add_route(s, endpoint(4)), Err(Error::Limit));
}
#[test]
fn unknown_stale_and_unmeasured_routes_not_selected() {
    let mut c = coordinator();
    let s = online(&mut c);
    let r = c
        .add_route(s, endpoint(2))
        .unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(
        c.choose_route(s, Objective::Control, RoutePolicy::Auto),
        Err(Error::Unknown)
    );
    assert_eq!(
        c.record_measurement(s, r, 1, link(10, 10, 10), true),
        Err(Error::Stale)
    );
    assert_eq!(
        c.record_measurement(s, r, 0, link(10, 10, 0), true),
        Err(Error::Invalid)
    );
    assert_eq!(
        c.record_measurement(s, r, 0, link(10, 10, 10), false),
        Err(Error::Busy)
    );
    assert_eq!(
        c.record_measurement(s, r, 0, link(10, 10, 10), true),
        Ok(())
    );
    assert_eq!(c.tick(8), Ok(()));
    assert_eq!(
        c.choose_route(s, Objective::Control, RoutePolicy::Auto),
        Err(Error::Unknown)
    );
}
#[test]
fn control_does_not_authorize_data_and_grant_is_exact() {
    let mut c = coordinator();
    let s = online(&mut c);
    let r = route(&mut c, s, 2, link(10, 100, 100));
    assert_eq!(
        c.grant_data(s, r, Objective::Control, 15),
        Err(Error::Invalid)
    );
    let forged = DataLease {
        session: s,
        route: r,
        objective: Objective::Model,
        generation: 1,
        expires_at: 15,
    };
    assert_eq!(c.validate_data(forged), Err(Error::Denied));
    let lease = grant(&mut c, s, r);
    assert_eq!(c.validate_data(lease), Ok(()));
    assert_eq!(
        c.validate_data(DataLease {
            objective: Objective::Activations,
            ..lease
        }),
        Err(Error::Denied)
    );
    assert_eq!(
        c.choose_route(s, Objective::Model, RoutePolicy::Auto),
        Err(Error::Busy)
    );
    assert_eq!(
        c.record_measurement(s, r, 0, link(10, 100, 100), true),
        Err(Error::Busy)
    );
}
#[test]
fn stale_measurement_quarantines_exact_lease_until_confirmed_stopped() {
    let mut c = coordinator();
    let s = online(&mut c);
    let r = route(&mut c, s, 2, link(10, 100, 100));
    let lease = grant(&mut c, s, r);
    assert_eq!(c.tick(8), Ok(()));
    assert_eq!(c.validate_data(lease), Err(Error::Denied));
    assert_eq!(c.uncertain_transfer(peer()), Some(lease));
    assert_eq!(
        c.confirmed_stopped(DataLease {
            generation: 999,
            ..lease
        }),
        Err(Error::Stale)
    );
    assert_eq!(c.confirmed_stopped(lease), Ok(()));
    assert_eq!(c.uncertain_transfer(peer()), None);
    assert_eq!(
        c.record_measurement(s, r, 8, link(10, 100, 100), true),
        Ok(())
    );
    assert!(c.grant_data(s, r, Objective::Model, 20).is_ok());
}
#[test]
fn removing_route_does_not_migrate_or_release_transfer() {
    let mut c = coordinator();
    let s = online(&mut c);
    let a = route(&mut c, s, 2, link(10, 100, 100));
    let b = route(&mut c, s, 3, link(20, 200, 200));
    let lease = grant(&mut c, s, a);
    assert_eq!(c.remove_route(s, a), Ok(()));
    assert_eq!(c.grant_data(s, b, Objective::Model, 15), Err(Error::Busy));
    assert_eq!(c.confirmed_stopped(lease), Ok(()));
    assert_eq!(
        c.choose_route(s, Objective::Model, RoutePolicy::Auto)
            .map(|r| r.id),
        Ok(b)
    );
}
#[test]
fn revoke_fences_reconnect_and_preserves_uncertainty() {
    let mut c = coordinator();
    let s = online(&mut c);
    let r = route(&mut c, s, 2, link(10, 100, 100));
    let lease = grant(&mut c, s, r);
    assert_eq!(c.revoke(peer()), Ok(()));
    assert_eq!(c.health(peer()), Some(Health::Revoked));
    assert_eq!(c.open_session(peer()), Err(Error::Denied));
    assert_eq!(c.begin_pairing(peer()), Err(Error::Denied));
    assert_eq!(c.validate_data(lease), Err(Error::Denied));
    assert_eq!(c.uncertain_transfer(peer()), Some(lease));
    assert_eq!(c.confirmed_stopped(lease), Ok(()));
}
#[test]
fn ipv6_supported_without_assuming_route_exists() {
    let mut c = coordinator();
    let s = online(&mut c);
    let v6 = Endpoint {
        interface: 1,
        source: "2001:db8::1".parse().unwrap_or_else(|e| panic!("{e:?}")),
        destination: "[2001:db8::2]:1234"
            .parse()
            .unwrap_or_else(|e| panic!("{e:?}")),
    };
    assert!(c.add_route(s, v6).is_ok());
    assert_eq!(
        c.add_route(
            s,
            Endpoint {
                source: endpoint(2).source,
                ..v6
            }
        ),
        Err(Error::Invalid)
    );
    assert_eq!(
        c.choose_route(s, Objective::Control, RoutePolicy::Auto),
        Err(Error::Unknown)
    );
}
#[test]
fn disconnect_and_reconnect_preserve_inflight_uncertainty() {
    let mut c = coordinator();
    let s = online(&mut c);
    let r = route(&mut c, s, 2, link(10, 100, 100));
    let lease = grant(&mut c, s, r);
    assert_eq!(c.disconnected(s), Ok(()));
    assert_eq!(c.health(peer()), Some(Health::Offline));
    assert_eq!(c.heartbeat(s, beat(2)), Err(Error::Offline));
    let next = c.open_session(peer()).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(c.disconnected(s), Err(Error::Stale));
    assert_eq!(c.heartbeat(next, beat(1)), Ok(()));
    assert_eq!(c.uncertain_transfer(peer()), Some(lease));
    assert_eq!(
        c.choose_route(next, Objective::Model, RoutePolicy::Auto),
        Err(Error::Busy)
    );
    assert_eq!(c.confirmed_stopped(lease), Ok(()));
}
#[test]
fn lease_expiry_precedes_fresh_heartbeat_and_measurement() {
    let mut c = coordinator();
    let s = online(&mut c);
    let r = route(&mut c, s, 2, link(10, 100, 100));
    let lease = c
        .grant_data(s, r, Objective::Model, 2)
        .unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(c.tick(2), Ok(()));
    assert_eq!(c.health(peer()), Some(Health::Online));
    assert_eq!(c.validate_data(lease), Err(Error::Denied));
    assert_eq!(c.uncertain_transfer(peer()), Some(lease));
    assert_eq!(c.confirmed_stopped(lease), Ok(()));
    assert!(c.grant_data(s, r, Objective::Model, 7).is_ok());
}

fn ram_beat(sequence: u64, budget: Option<u64>) -> Heartbeat {
    Heartbeat {
        sequence,
        metrics: Some(Metrics {
            cpu_basis_points: None,
            ram_installed_bytes: Some(4096),
            ram_available_bytes: Some(2048),
            ram_reservable_bytes: budget,
            gpu_vram_bytes: None,
            uptime_seconds: None,
        }),
    }
}

fn memory_request() -> MemoryRequest {
    MemoryRequest {
        incarnation: 1,
        job: 42,
        review: [7; 32],
        pool: 1,
        bytes: 1024,
        expires_at: 15,
    }
}

#[test]
fn memory_requires_approved_budget_and_excludes_duplicate_reservations() {
    let mut c = coordinator();
    let s = online(&mut c);
    let request = memory_request();
    assert_eq!(c.reserve_memory(s, request), Err(Error::Denied));
    assert_eq!(c.heartbeat(s, ram_beat(2, Some(1023))), Ok(()));
    assert_eq!(c.reserve_memory(s, request), Err(Error::Denied));
    assert_eq!(c.heartbeat(s, ram_beat(3, Some(4096))), Ok(()));
    assert_eq!(c.reserve_memory(s, request), Err(Error::Denied));
    assert_eq!(c.heartbeat(s, ram_beat(4, Some(1024))), Ok(()));
    let lease = c
        .reserve_memory(s, request)
        .unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(c.validate_memory(lease), Ok(()));
    assert_eq!(c.reserve_memory(s, request), Err(Error::Busy));
    assert_eq!(
        c.confirmed_memory_released(lease, [0; 32]),
        Err(Error::Denied)
    );
    assert_eq!(c.confirmed_memory_released(lease, [8; 32]), Ok(()));
    assert_eq!(c.reserve_memory(s, request), Err(Error::Denied));
    assert_eq!(c.heartbeat(s, ram_beat(5, Some(1024))), Ok(()));
    let next = c
        .reserve_memory(s, request)
        .unwrap_or_else(|e| panic!("{e:?}"));
    assert_ne!(lease.generation, next.generation);
    assert_eq!(
        c.confirmed_memory_released(lease, [8; 32]),
        Err(Error::Stale)
    );
}

#[test]
fn memory_disconnect_reconnect_and_expiry_require_positive_release() {
    let mut c = coordinator();
    let s = online(&mut c);
    assert_eq!(c.heartbeat(s, ram_beat(2, Some(1024))), Ok(()));
    let lease = c
        .reserve_memory(s, memory_request())
        .unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(c.disconnected(s), Ok(()));
    assert_eq!(c.uncertain_memory(peer()), Some(lease));
    let next = c.open_session(peer()).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(c.heartbeat(next, ram_beat(1, Some(1024))), Ok(()));
    assert_eq!(c.reserve_memory(next, memory_request()), Err(Error::Busy));
    assert_eq!(c.validate_memory(lease), Err(Error::Stale));
    assert_eq!(c.confirmed_memory_released(lease, [8; 32]), Ok(()));
    assert_eq!(c.heartbeat(next, ram_beat(2, Some(1024))), Ok(()));
    let new_lease = c
        .reserve_memory(next, memory_request())
        .unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(c.tick(15), Ok(()));
    assert_eq!(c.uncertain_memory(peer()), Some(new_lease));
    assert_eq!(c.validate_memory(new_lease), Err(Error::Denied));
    assert_eq!(c.revoke(peer()), Ok(()));
    assert_eq!(c.uncertain_memory(peer()), Some(new_lease));
    assert_eq!(c.confirmed_memory_released(new_lease, [9; 32]), Ok(()));
}

#[test]
fn joint_release_validates_both_leases_before_releasing_either() {
    let mut c = coordinator();
    let s = online(&mut c);
    assert_eq!(c.heartbeat(s, ram_beat(2, Some(1024))), Ok(()));
    let r = route(&mut c, s, 2, link(10, 100, 100));
    let memory = c
        .reserve_memory(s, memory_request())
        .unwrap_or_else(|e| panic!("{e:?}"));
    let data = c
        .grant_data(s, r, Objective::Activations, 15)
        .unwrap_or_else(|e| panic!("{e:?}"));
    let mut wrong = data;
    wrong.generation += 1;
    assert_eq!(
        c.confirmed_joint_release(memory, wrong, [8; 32]),
        Err(Error::Stale)
    );
    assert_eq!(c.validate_memory(memory), Ok(()));
    assert_eq!(c.validate_data(data), Ok(()));
    c.disconnected(s).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(c.confirmed_joint_release(memory, data, [8; 32]), Ok(()));
    assert_eq!(c.uncertain_memory(peer()), None);
    assert_eq!(c.uncertain_transfer(peer()), None);
}
