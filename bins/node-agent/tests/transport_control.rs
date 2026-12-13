//! F19 control lease observations used by F23.
#![allow(clippy::unwrap_used)]
use ai_node_agent::control::*;

#[test]
fn leased_route_requires_live_exact_data_lease() {
    let mut coordinator = Coordinator::new(Limits {
        peers: 2,
        pending: 2,
        routes_per_peer: 2,
        pairing_ttl: 10,
        heartbeat_ttl: 10,
        measurement_ttl: 5,
    })
    .unwrap();
    let peer = [1; 32];
    let challenge = coordinator.begin_pairing(peer).unwrap();
    coordinator.confirm_pairing(challenge, peer).unwrap();
    let session = coordinator.open_session(peer).unwrap();
    coordinator
        .heartbeat(
            session,
            Heartbeat {
                sequence: 1,
                metrics: None,
            },
        )
        .unwrap();
    let endpoint = Endpoint {
        interface: 2,
        source: "192.168.10.1".parse().unwrap(),
        destination: "192.168.10.2:23457".parse().unwrap(),
    };
    let route = coordinator.add_route(session, endpoint).unwrap();
    let metrics = LinkMetrics {
        rtt_micros: 10,
        jitter_micros: None,
        loss_basis_points: None,
        outbound_bps: 1000,
        inbound_bps: 900,
    };
    coordinator
        .record_measurement(session, route, 0, metrics, true)
        .unwrap();
    let lease = coordinator
        .grant_data(session, route, Objective::Activations, 20)
        .unwrap();
    assert_eq!(coordinator.leased_route(lease), Ok((endpoint, 0, metrics)));
    let wrong = DataLease {
        generation: lease.generation + 1,
        ..lease
    };
    assert!(coordinator.leased_route(wrong).is_err());
    coordinator.tick(5).unwrap();
    assert!(coordinator.leased_route(lease).is_err());
    assert_eq!(coordinator.uncertain_transfer(peer), Some(lease));
    coordinator.confirmed_stopped(lease).unwrap();
    assert_eq!(coordinator.uncertain_transfer(peer), None);
}
