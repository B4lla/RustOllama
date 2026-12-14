use ai_ipc::frame;
use ai_ipc::node_wire::*;
use sha2::{Digest, Sha256};
use std::io::Cursor;
fn hash(b: &[u8]) -> Hash {
    Sha256::digest(b).into()
}
fn hello() -> Hello {
    Hello {
        major: 1,
        minor: 0,
        capabilities: WORKSPACE_V1,
        control_bytes: 4096,
        chunk_bytes: 3,
        manifest_bytes: 1024,
        slots: 16,
        transfer_bytes: 128,
    }
}
fn limits() -> Result<Negotiated> {
    negotiate_workspace(&hello(), &hello())
}
fn binding() -> Binding {
    Binding {
        channel: [1; 32],
        epoch: 3,
        generation: 4,
        grant_digest: [2; 32],
    }
}
fn transfer() -> Transfer {
    Transfer {
        plan: [3; 32],
        manifest: hash(b"manifest"),
        manifest_bytes: 8,
        logical_bytes: 7,
        payload_bytes: 7,
        file_slots: 3,
    }
}
fn ctrl(seq: u64, body: control::Body) -> Control {
    Control {
        fence: Some(Fence::new(binding(), transfer().plan, seq)),
        body: Some(body),
    }
}
fn data(seq: u64, ordinal: u32, index: u32, payload: &[u8]) -> Data {
    Data {
        fence: Some(Fence::new(binding(), transfer().plan, seq)),
        slot: Some(Slot { ordinal, index }),
        hash: hash(payload).to_vec(),
        payload: payload.to_vec(),
    }
}
fn receiver() -> Result<Gate> {
    Gate::new(binding(), transfer(), limits()?, Role::Receiver)
}
fn offer(g: &mut Gate) -> Result<()> {
    g.accept_control(&ctrl(1, control::Body::Offer(Offer::from(transfer()))))
}
#[test]
fn negotiation_only_intersection_and_hard_frame_limits() -> Result<()> {
    let mut remote = hello();
    remote.minor = 4;
    remote.chunk_bytes = 2;
    remote.control_bytes = 2048;
    remote.capabilities |= 1 << 35;
    let n = negotiate_workspace(&hello(), &remote)?;
    assert_eq!(n.minor, 0);
    assert_eq!(n.chunk_bytes, 2);
    assert_eq!(n.control_bytes, 2048);
    remote.capabilities &= !RESUME;
    assert!(matches!(
        negotiate_workspace(&hello(), &remote),
        Err(Error::Incompatible)
    ));
    remote = hello();
    remote.major = 2;
    assert!(matches!(
        negotiate_workspace(&hello(), &remote),
        Err(Error::Incompatible)
    ));
    remote = hello();
    remote.chunk_bytes = MAX_CHUNK + 1;
    assert!(matches!(
        negotiate_workspace(&hello(), &remote),
        Err(Error::Limit)
    ));
    let mut wire = Cursor::new(2049u32.to_be_bytes());
    assert!(matches!(
        read_control(&mut wire, n),
        Err(Error::Frame(frame::FrameError::TooLarge))
    ));
    assert_eq!(wire.position(), 4);
    Ok(())
}
#[test]
fn codec_roundtrip_and_strict_unknown_field_rejection() -> Result<()> {
    let mut wire = Vec::new();
    let h = hello();
    write_hello(&mut wire, &h)?;
    assert_eq!(read_hello(&mut Cursor::new(wire))?, Some(h));
    let n = limits()?;
    let msg = ctrl(1, control::Body::Offer(Offer::from(transfer())));
    let mut wire = Vec::new();
    write_control(&mut wire, n, &msg)?;
    assert_eq!(read_control(&mut Cursor::new(&wire))?, Some(msg));
    let mut malformed = wire[4..].to_vec();
    malformed.extend([0x78, 1]); // unknown tag 15
    let mut wire = Vec::new();
    frame::write_frame(&mut wire, frame::FrameKind::Control, &malformed)?;
    assert!(matches!(
        read_control(&mut Cursor::new(wire), n),
        Err(Error::Invalid)
    ));
    let msg = data(1, 0, 0, b"man");
    let mut wire = Vec::new();
    write_data(&mut wire, n, &msg)?;
    assert_eq!(read_data(&mut Cursor::new(wire), n)?, Some(msg));
    Ok(())
}
#[test]
fn independent_sequences_and_manifest_assembly() -> Result<()> {
    let mut g = receiver()?;
    offer(&mut g)?;
    let mut a = ManifestAssembler::new(transfer(), limits()?)?;
    for (i, p) in [b"man".as_slice(), b"ife".as_slice(), b"st".as_slice()]
        .into_iter()
        .enumerate()
    {
        let d = data(i as u64 + 1, 0, i as u32, p);
        g.accept_data(&d)?;
        a.push(&d)?;
        if i == 0 {
            g.accept_control(&ctrl(2, control::Body::Heartbeat(Heartbeat {})))?;
        }
    }
    assert_eq!(a.finish()?, b"manifest");
    assert_eq!(g.control_sequence(), 2);
    assert_eq!(g.data_sequence(), 3);
    g.attach_file_slots(&[FileSlots {
        ordinal: 2,
        bytes: 7,
    }])?;
    g.accept_data(&data(4, 2, 2, b"g"))?;
    assert!(matches!(
        g.accept_data(&data(4, 2, 2, b"g")),
        Err(Error::Replay)
    ));
    assert!(g.closed());
    Ok(())
}
#[test]
fn wrong_fence_gap_slot_and_hash_poison_channel() -> Result<()> {
    let mut g = receiver()?;
    let mut m = ctrl(1, control::Body::Offer(Offer::from(transfer())));
    m.fence.as_mut().ok_or(Error::Invalid)?.generation += 1;
    assert!(matches!(g.accept_control(&m), Err(Error::Binding)));
    assert!(g.closed());
    let mut g = receiver()?;
    offer(&mut g)?;
    assert!(matches!(
        g.accept_data(&data(2, 0, 0, b"man")),
        Err(Error::Gap)
    ));
    let mut g = receiver()?;
    offer(&mut g)?;
    assert!(g.accept_data(&data(1, 2, 0, b"abc")).is_err()); // no table
    let mut g = receiver()?;
    offer(&mut g)?;
    g.attach_file_slots(&[FileSlots {
        ordinal: 2,
        bytes: 7,
    }])?;
    assert!(g.accept_data(&data(1, 2, 2, b"abc")).is_err());
    assert!(g.closed());
    let mut g = receiver()?;
    offer(&mut g)?;
    let mut d = data(1, 0, 0, b"man");
    d.hash = [5; 32].to_vec();
    assert!(matches!(g.accept_data(&d), Err(Error::Digest)));
    Ok(())
}
#[test]
fn need_pages_and_finish_are_directional_declarations() -> Result<()> {
    let mut g = Gate::new(binding(), transfer(), limits()?, Role::Source)?;
    g.attach_file_slots(&[FileSlots {
        ordinal: 2,
        bytes: 7,
    }])?;
    g.mark_offer_sent(&Offer::from(transfer()))?;
    g.accept_control(&ctrl(
        1,
        control::Body::Need(Need {
            slots: vec![
                Slot {
                    ordinal: 0,
                    index: 0,
                },
                Slot {
                    ordinal: 2,
                    index: 2,
                },
            ],
        }),
    ))?;
    g.accept_control(&ctrl(
        2,
        control::Body::Ack(Ack {
            slot: Some(Slot {
                ordinal: 2,
                index: 2,
            }),
            hash: hash(b"g").to_vec(),
        }),
    ))?;
    g.accept_control(&ctrl(
        3,
        control::Body::Finish(Finish {
            manifest: transfer().manifest.to_vec(),
            receipt: [4; 32].to_vec(),
        }),
    ))?;
    assert!(g.closed());
    let mut g = Gate::new(binding(), transfer(), limits()?, Role::Source)?;
    g.mark_offer_sent(&Offer::from(transfer()))?;
    assert!(
        g.accept_control(&ctrl(
            1,
            control::Body::Need(Need {
                slots: vec![
                    Slot {
                        ordinal: 0,
                        index: 0
                    },
                    Slot {
                        ordinal: 0,
                        index: 0
                    }
                ]
            })
        ))
        .is_err()
    );
    Ok(())
}
#[test]
fn individual_hashes_do_not_prove_full_manifest() -> Result<()> {
    let mut a = ManifestAssembler::new(transfer(), limits()?)?;
    a.push(&data(1, 0, 0, b"bad"))?;
    a.push(&data(2, 0, 1, b"ife"))?;
    a.push(&data(3, 0, 2, b"st"))?;
    assert!(matches!(a.finish(), Err(Error::Digest)));
    Ok(())
}
