#![allow(clippy::unwrap_used)]
use ai_git_inspect::{LineCount, review::*};
const A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
fn status() -> Vec<u8> {
    format!("# branch.oid {A}\0# branch.head develop\0? new.txt\0").into_bytes()
}

#[test]
fn joins_by_exact_path_not_position() {
    let r = correlate(b"M\0a\0R100\0old\0new\0", b"2\t1\t\0old\0new\0-\t-\ta\0").unwrap();
    assert_eq!(r[0].lines, LineCount::Binary);
    assert_eq!(
        r[1].lines,
        LineCount::Text {
            added: 2,
            deleted: 1
        }
    );
}
#[test]
fn rejects_missing_extra_and_duplicate_rows() {
    assert_eq!(correlate(b"M\0a\0", b""), Err(ReviewError::Mismatch));
    assert_eq!(correlate(b"", b"1\t0\ta\0"), Err(ReviewError::Mismatch));
    assert_eq!(
        correlate(b"M\0a\0", b"1\t0\ta\x001\t0\ta\0"),
        Err(ReviewError::Duplicate)
    );
    assert_eq!(
        correlate(b"M\0a\0M\0a\0", b"1\t0\ta\0"),
        Err(ReviewError::Duplicate)
    );
}
#[test]
fn rename_direction_and_non_utf8() {
    assert_eq!(
        correlate(b"R100\0a\0b\0", b"0\t0\t\0b\0a\0"),
        Err(ReviewError::Mismatch)
    );
    assert!(correlate(b"M\0\xff\0", b"1\t1\t\xff\0").is_ok());
}
#[test]
fn separate_staged_and_working_and_untracked() {
    let s = status();
    let r = local_review(&s, (b"M\0a\0", b"1\t0\ta\0"), (b"M\0a\0", b"0\t2\ta\0"), &s).unwrap();
    assert_eq!(r.untracked, vec![b"new.txt".to_vec()]);
    assert_ne!(r.staged[0].lines, r.working[0].lines);
}
#[test]
fn rejects_observed_drift() {
    let s = status();
    let mut t = s.clone();
    t.extend_from_slice(b"? another\0");
    assert_eq!(
        local_review(&s, (b"", b""), (b"", b""), &t),
        Err(ReviewError::Drift)
    );
}
#[test]
fn index_missing_conflict_stage_is_not_empty_blob() {
    let raw = format!("100644 {A} 1\tfile\0").to_owned() + &format!("100755 {B} 3\tfile\0");
    let r = parse_index(raw.as_bytes()).unwrap();
    assert!(r[0].conflicted());
    assert!(r[0].at_stage(2).is_none());
    assert_eq!(r[0].at_stage(3).unwrap().oid, B);
}
#[test]
fn index_rejects_duplicate_and_mixed_stage() {
    let a = format!("100644 {A} 0\tfile\0");
    let b = format!("100644 {B} 2\tfile\0");
    assert_eq!(
        parse_index((a.clone() + &b).as_bytes()),
        Err(ReviewError::Mismatch)
    );
    assert_eq!(
        parse_index((a.clone() + &a).as_bytes()),
        Err(ReviewError::Duplicate)
    );
}
#[test]
fn index_checks_width_and_framing() {
    let a = format!("100644 {A} 0\ta\0");
    let b = format!("100644 {} 0\tb\0", "b".repeat(64));
    assert_eq!(
        parse_index((a.clone() + &b).as_bytes()),
        Err(ReviewError::Mismatch)
    );
    assert!(parse_index(&a.as_bytes()[..a.len() - 1]).is_err());
}
#[test]
fn hunk_numbers_and_alignment() {
    let h = parse_hunks(b"@@ -4,3 +4,4 @@ fn x\n keep\n-old\n+new\n+extra\n tail\n").unwrap();
    assert_eq!(h[0].lines[1].old, Some(5));
    assert_eq!(h[0].lines[3].new, Some(6));
    let rows = side_by_side(&h[0]).unwrap();
    assert_eq!(
        rows,
        vec![
            SideRow {
                old: Some(0),
                new: Some(0)
            },
            SideRow {
                old: Some(1),
                new: Some(2)
            },
            SideRow {
                old: None,
                new: Some(3)
            },
            SideRow {
                old: Some(4),
                new: Some(4)
            }
        ]
    );
}
#[test]
fn empty_side_and_implicit_counts() {
    let h = parse_hunks(b"@@ -0,0 +1 @@\n+x\n").unwrap();
    assert_eq!(h[0].lines[0].old, None);
    assert_eq!(h[0].lines[0].new, Some(1));
    assert!(parse_hunks(b"@@ -1 +0,0 @@\n-x\n").is_ok());
}
#[test]
fn missing_newline_markers_and_raw_bytes() {
    let h = parse_hunks(b"@@ -1 +1 @@\n-\xff\r\n\\ No newline at end of file\n+\x80\n\\ No newline at end of file\n").unwrap();
    assert_eq!(h[0].lines[0].bytes, b"\xff\r");
    assert!(h[0].lines.iter().all(|l| l.no_newline));
    assert_eq!(
        parse_hunks(b"@@ -1,2 +0,0 @@\n-a\n\\ No newline at end of file\n-b\n"),
        Err(ReviewError::Marker)
    );
}
#[test]
fn rejects_partial_overlapping_and_combined_hunks() {
    assert_eq!(
        parse_hunks(b"@@ -1,2 +1 @@\n-a\n+b\n"),
        Err(ReviewError::Range)
    );
    assert_eq!(
        parse_hunks(b"@@ -1 +1 @@\n-a\n+b\n@@ -1 +2 @@\n-a\n+c\n"),
        Err(ReviewError::Range)
    );
    assert!(parse_hunks(b"@@@ -1 -1 +1 @@@\n").is_err());
    assert!(parse_hunks(b"diff --git a/a b/a\n").is_err());
}
#[test]
fn rejects_overflow_and_caps() {
    assert!(parse_hunks(b"@@ -18446744073709551615,2 +1 @@\n").is_err());
    assert_eq!(parse_hunks(b"@@ -1,65537 +1 @@\n"), Err(ReviewError::Limit));
    assert!(parse_hunks(b"@@ -1 +1 @@\n-a\n+b").is_err());
}
