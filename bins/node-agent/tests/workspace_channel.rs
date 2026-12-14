use ai_ipc::node_wire::*;
use ai_node_agent::{
    control::{Coordinator, DataLease, Endpoint, Limits, LinkMetrics, Objective},
    workspace_channel::{Error as ChannelError, WorkspaceChannel},
};
use ai_performance::traffic::{Priority, TrafficLimits};
use std::{
    io::Cursor,
    net::{IpAddr, Ipv4Addr, SocketAddr},
};
type TestResult = std::result::Result<(), Box<dyn std::error::Error>>;
fn c_error(e: ai_node_agent::control::Error) -> std::io::Error {
    std::io::Error::other(format!("{e:?}"))
}
fn fixture() -> std::result::Result<
    (
        Coordinator,
        DataLease,
        Binding,
        Transfer,
        Negotiated,
        TrafficLimits,
    ),
    Box<dyn std::error::Error>,
> {
    let mut c = Coordinator::new(Limits {
        peers: 2,
        pending: 2,
        routes_per_peer: 2,
        pairing_ttl: 10,
        heartbeat_ttl: 20,
        measurement_ttl: 8,
    })
    .map_err(c_error)?;
    let peer = [1; 32];
    let challenge = c.begin_pairing(peer).map_err(c_error)?;
    c.confirm_pairing(challenge, peer).map_err(c_error)?;
    let s = c.open_session(peer).map_err(c_error)?;
    c.heartbeat(
        s,
        ai_node_agent::control::Heartbeat {
            sequence: 1,
            metrics: None,
        },
    )
    .map_err(c_error)?;
    let r = c
        .add_route(
            s,
            Endpoint {
                interface: 1,
                source: IpAddr::V4(Ipv4Addr::new(192, 0, 2, 1)),
                destination: SocketAddr::from(([192, 0, 2, 2], 1234)),
            },
        )
        .map_err(c_error)?;
    c.record_measurement(
        s,
        r,
        0,
        LinkMetrics {
            rtt_micros: 10,
            jitter_micros: None,
            loss_basis_points: None,
            outbound_bps: 100,
            inbound_bps: 100,
        },
        true,
    )
    .map_err(c_error)?;
    let lease = c
        .grant_data(s, r, Objective::Workspace, 15)
        .map_err(c_error)?;
    let b = Binding {
        channel: [2; 32],
        epoch: s.epoch,
        generation: lease.generation,
        grant_digest: [3; 32],
    };
    let t = Transfer {
        plan: [4; 32],
        manifest: [5; 32],
        manifest_bytes: 3,
        logical_bytes: 3,
        payload_bytes: 3,
        file_slots: 1,
    };
    let h = Hello {
        major: 1,
        minor: 0,
        capabilities: WORKSPACE_V1,
        control_bytes: 4096,
        chunk_bytes: 3,
        manifest_bytes: 1024,
        slots: 16,
        transfer_bytes: 128,
    };
    let n = negotiate_workspace(&h, &h)?;
    let q = TrafficLimits {
        control_bytes: 20,
        control_items: 2,
        control_item_bytes: 20,
        data_bytes: 10,
        data_items: 2,
        data_item_bytes: 10,
    };
    Ok((c, lease, b, t, n, q))
}
fn msg(b: Binding, t: Transfer, sequence: u64, body: ai_ipc::node_wire::control::Body) -> Control {
    Control {
        fence: Some(Fence::new(b, t.plan, sequence)),
        body: Some(body),
    }
}
#[test]
fn route_loss_fences_channel_and_keeps_credits_and_lease() -> TestResult {
    let (mut c, l, b, t, n, q) = fixture()?;
    let mut channel = WorkspaceChannel::new(&mut c, l, b, t, n, Role::Receiver, q)?;
    assert!(matches!(
        WorkspaceChannel::new(&mut c, l, b, t, n, Role::Receiver, q),
        Err(ChannelError::Lease(_))
    ));
    assert!(c.confirmed_stopped(l).is_err());
    let frame = msg(
        b,
        t,
        1,
        ai_ipc::node_wire::control::Body::Offer(Offer::from(t)),
    );
    let mut wire = Vec::new();
    write_control(&mut wire, n, &frame)?;
    assert_eq!(channel.receive_control(&c, &mut Cursor::new(wire))?, frame);
    channel.attach_file_slots(
        &c,
        &[FileSlots {
            ordinal: 1,
            bytes: 3,
        }],
    )?;
    let data = channel.reserve(&c, Priority::Workspace, 10)?;
    assert_eq!(channel.next_data(&c)?.map(|d| d.ticket), Some(data));
    let cancel = channel.reserve(&c, Priority::Control, 20)?;
    assert_eq!(channel.next_control(&c)?.map(|d| d.ticket), Some(cancel));
    assert!(matches!(
        channel.reserve(&c, Priority::Interactive, 1),
        Err(ChannelError::Binding)
    ));
    c.tick(8).map_err(c_error)?;
    assert_eq!(c.uncertain_transfer(l.session.peer), Some(l));
    assert!(matches!(channel.next_data(&c), Err(ChannelError::Lease(_))));
    assert!(channel.status().stopped);
    assert_eq!(channel.status().data_bytes, 10);
    assert!(matches!(
        channel.confirm_cleanup(&mut c, true),
        Err(ChannelError::CleanupPending)
    ));
    assert!(channel.release_buffer(data, false).is_err());
    channel.release_buffer(data, true)?;
    channel.release_buffer(cancel, true)?;
    assert!(matches!(
        channel.confirm_cleanup(&mut c, false),
        Err(ChannelError::CleanupPending)
    ));
    channel.confirm_cleanup(&mut c, true)?;
    assert_eq!(c.uncertain_transfer(l.session.peer), None);
    assert!(channel.confirm_cleanup(&mut c, true).is_err());
    Ok(())
}
#[test]
fn invalid_frame_and_cancel_never_release_automatically() -> TestResult {
    let (mut c, l, b, t, n, q) = fixture()?;
    let mut wrong = b;
    wrong.epoch += 1;
    assert!(matches!(
        WorkspaceChannel::new(&mut c, l, wrong, t, n, Role::Receiver, q),
        Err(ChannelError::Binding)
    ));
    let mut channel = WorkspaceChannel::new(&mut c, l, b, t, n, Role::Receiver, q)?;
    let mut bytes = Cursor::new([0xff; 4]);
    assert!(channel.receive_control(&c, &mut bytes).is_err());
    assert!(channel.status().stopped);
    assert!(c.validate_data(l).is_ok());
    channel.confirm_cleanup(&mut c, true)?;
    assert!(c.validate_data(l).is_err());
    let (mut c, l, b, t, n, q) = fixture()?;
    let mut channel = WorkspaceChannel::new(&mut c, l, b, t, n, Role::Receiver, q)?;
    channel.accept_control(
        &c,
        &msg(
            b,
            t,
            1,
            ai_ipc::node_wire::control::Body::Cancel(Cancel { reason: 1 }),
        ),
    )?;
    assert!(channel.status().stopped);
    assert!(c.validate_data(l).is_ok());
    assert!(
        channel
            .accept_control(
                &c,
                &msg(
                    b,
                    t,
                    2,
                    ai_ipc::node_wire::control::Body::Offer(Offer::from(t))
                )
            )
            .is_err()
    );
    channel.confirm_cleanup(&mut c, true)?;
    Ok(())
}
