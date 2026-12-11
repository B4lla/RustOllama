#![allow(clippy::unwrap_used, clippy::expect_used)]
use ai_terminal::replay::*;

#[test]
fn independent_cursors_and_eviction_report_exact_gaps() {
    let mut r = ReplayBuffer::new(5).unwrap();
    r.append(b"abc").unwrap();
    let a = r.page(0, 2).unwrap();
    assert_eq!(a.bytes, b"ab");
    assert_eq!(a.next, 2);
    r.append(b"defg").unwrap();
    assert_eq!(
        r.bounds(),
        ReplayBounds {
            first: 2,
            next: 7,
            retained: 5
        }
    );
    let b = r.page(0, 3).unwrap();
    assert_eq!(b.gap_bytes, 2);
    assert_eq!(b.bytes, b"cde");
    assert_eq!(b.next, 5);
    assert_eq!(r.page(a.next, 5).unwrap().bytes, b"cdefg");
    assert_eq!(r.page(b.next, 5).unwrap().bytes, b"fg");
}
#[test]
fn large_append_and_clear_do_not_reset_absolute_position() {
    let mut r = ReplayBuffer::new(3).unwrap();
    r.append(b"0123456789").unwrap();
    assert_eq!(r.page(0, 3).unwrap().bytes, b"789");
    assert_eq!(r.page(0, 3).unwrap().gap_bytes, 7);
    r.clear_retained();
    assert_eq!(r.page(0, 3).unwrap().gap_bytes, 10);
    r.append(b"x").unwrap();
    assert_eq!(r.page(10, 3).unwrap().bytes, b"x");
}
#[test]
fn arbitrary_split_bytes_and_bounds() {
    let mut r = ReplayBuffer::new(10).unwrap();
    r.append(&[0x1b, b'[', 0xc3]).unwrap();
    r.append(&[0xa9, 0]).unwrap();
    assert_eq!(r.page(0, 3).unwrap().bytes, [0x1b, b'[', 0xc3]);
    assert_eq!(r.page(3, 5).unwrap().bytes, [0xa9, 0]);
    assert!(matches!(r.page(6, 1), Err(ReplayError::FutureCursor)));
    assert!(matches!(r.page(0, 0), Err(ReplayError::Limit)));
    assert!(ReplayBuffer::new(MAX_REPLAY_BYTES + 1).is_err());
    assert!(r.page(0, MAX_PAGE_BYTES + 1).is_err());
}
