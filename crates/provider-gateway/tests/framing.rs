#![allow(clippy::unwrap_used, clippy::expect_used)]
use ai_provider_gateway::framing::{Decoder, Error, MAX_FRAME_BYTES};
#[test]
fn fragmented_utf8_and_multiple_frames_preserve_bytes() {
    let mut d = Decoder::new(128).unwrap();
    let mut frames = Vec::new();
    let data = "{\"text\":\"café\"}\r\n{\"id\":2}\n".as_bytes();
    for b in data {
        d.push(&[*b], |s| {
            frames.push(s.to_owned());
            Ok(())
        })
        .unwrap();
    }
    assert_eq!(frames, vec!["{\"text\":\"café\"}", "{\"id\":2}"]);
    assert_eq!(d.pending_bytes(), 0);
    d.finish().unwrap();
    assert_eq!(d.push(b"{}\n", |_| Ok(())), Err(Error::Closed));
}
#[test]
fn oversized_fragment_poisoned_without_retaining_bytes() {
    let mut d = Decoder::new(4).unwrap();
    d.push(b"{123", |_| Ok(())).unwrap();
    assert_eq!(d.push(b"}\n", |_| Ok(())), Err(Error::Limit));
    assert_eq!(d.pending_bytes(), 0);
    assert_eq!(d.push(b"{}\n", |_| Ok(())), Err(Error::Poisoned));
    assert!(Decoder::new(MAX_FRAME_BYTES + 1).is_err());
}
#[test]
fn truncated_eof_is_not_complete() {
    let mut d = Decoder::new(32).unwrap();
    d.push(b"{}", |_| panic!("incomplete frame delivered"))
        .unwrap();
    assert_eq!(d.finish(), Err(Error::Truncated));
    assert_eq!(d.finish(), Err(Error::Poisoned));
}
#[test]
fn invalid_frames_poison_without_resync() {
    for (data, error) in [
        (b"\n".as_slice(), Error::Empty),
        (b"[]\n".as_slice(), Error::Invalid),
        (b"{\xff}\n".as_slice(), Error::Utf8),
        (b"{\0}\n".as_slice(), Error::Invalid),
        (b"{\r}\n".as_slice(), Error::Invalid),
    ] {
        let mut d = Decoder::new(32).unwrap();
        assert_eq!(
            d.push(data, |_| panic!("invalid frame delivered")),
            Err(error)
        );
        assert_eq!(d.push(b"{}\n", |_| Ok(())), Err(Error::Poisoned));
    }
}
#[test]
fn consumer_failure_never_replays_previous_frames() {
    let mut d = Decoder::new(32).unwrap();
    let mut calls = 0;
    assert_eq!(
        d.push(b"{}\n{\"x\":1}\n{}\n", |_| {
            calls += 1;
            if calls == 2 {
                Err(Error::Invalid)
            } else {
                Ok(())
            }
        }),
        Err(Error::Consumer)
    );
    assert_eq!(calls, 2);
    assert_eq!(
        d.push(b"{}\n", |_| panic!("replayed frame")),
        Err(Error::Poisoned)
    );
}
