use ai_git_inspect::{
    Branch, ChangeKind, EntryKind, Head, LineCount, MAX_BYTES, MAX_RECORDS, ParseError,
    parse_changes, parse_numstat, parse_status,
};

#[test]
fn actual_dirty_tree_keeps_staging_separate() -> Result<(), ParseError> {
    let status = parse_status(include_bytes!("fixtures/dirty.status"))?;
    assert_eq!(status.branch, Branch::Named(b"feature".to_vec()));
    let tracking = status.tracking.ok_or(ParseError::Header)?;
    assert_eq!(
        (tracking.upstream, tracking.ahead, tracking.behind),
        (b"base".to_vec(), Some(1), Some(1))
    );
    assert_eq!(status.entries.len(), 5);
    let both = status
        .entries
        .iter()
        .find(|e| e.path == b"both.txt")
        .ok_or(ParseError::Record)?;
    assert!(both.staged() && both.unstaged());
    let renamed = status
        .entries
        .iter()
        .find(|e| e.kind == EntryKind::Rename)
        .ok_or(ParseError::Record)?;
    assert_eq!(renamed.path, b"new name.txt");
    assert_eq!(
        renamed.original_path.as_deref(),
        Some(b"old name.txt".as_slice())
    );
    assert_eq!(renamed.similarity, Some(100));
    assert!(renamed.staged() && !renamed.unstaged());
    assert!(status.entries.iter().any(|e| e.kind == EntryKind::Untracked
        && e.path == b"untracked space.txt"
        && !e.staged()
        && !e.unstaged()));
    Ok(())
}
#[test]
fn actual_unborn_and_detached() -> Result<(), ParseError> {
    let unborn = parse_status(include_bytes!("fixtures/unborn.status"))?;
    assert_eq!(unborn.head, Head::Unborn);
    assert_eq!(unborn.branch, Branch::Named(b"base".to_vec()));
    assert!(unborn.entries.is_empty() && unborn.tracking.is_none());
    let detached = parse_status(include_bytes!("fixtures/detached.status"))?;
    assert!(matches!(detached.head, Head::Commit(_)));
    assert_eq!(detached.branch, Branch::Detached);
    assert!(detached.tracking.is_none());
    Ok(())
}
#[test]
fn actual_conflict_not_ordinary_modification() -> Result<(), ParseError> {
    let s = parse_status(include_bytes!("fixtures/conflict.status"))?;
    let e = s
        .entries
        .iter()
        .find(|e| e.kind == EntryKind::Unmerged)
        .ok_or(ParseError::Record)?;
    assert_eq!(e.path, b"conflict.txt");
    assert_eq!(e.xy, Some(*b"UU"));
    assert_eq!(e.objects.len(), 3);
    assert_eq!(e.modes.len(), 4);
    assert!(!e.staged() && !e.unstaged());
    Ok(())
}
#[test]
fn actual_branch_diff_and_working_changes_are_independent() -> Result<(), ParseError> {
    let branch = parse_changes(include_bytes!("fixtures/branch.changes"))?;
    let staged = parse_changes(include_bytes!("fixtures/staged.changes"))?;
    let working = parse_changes(include_bytes!("fixtures/working.changes"))?;
    assert!(
        branch
            .iter()
            .any(|c| c.kind == ChangeKind::Added && c.path == b"feature.txt")
    );
    assert!(
        !branch
            .iter()
            .any(|c| c.path == b"base.txt" || c.path == b"both.txt")
    );
    let rename = staged
        .iter()
        .find(|c| c.kind == ChangeKind::Rename)
        .ok_or(ParseError::Record)?;
    assert_eq!(
        rename.original_path.as_deref(),
        Some(b"old name.txt".as_slice())
    );
    assert_eq!(rename.path, b"new name.txt");
    assert_eq!(rename.score, Some(100));
    assert!(
        working
            .iter()
            .any(|c| c.kind == ChangeKind::Deleted && c.path == b"gone.txt")
    );
    assert!(!working.iter().any(|c| c.kind == ChangeKind::Rename));
    Ok(())
}
#[test]
fn actual_binary_and_rename_numstat() -> Result<(), ParseError> {
    let working = parse_numstat(include_bytes!("fixtures/working.numstat"))?;
    assert!(
        working
            .iter()
            .any(|n| n.path == b"binary.dat" && n.count == LineCount::Binary)
    );
    assert!(working.iter().any(|n| n.path == b"gone.txt"
        && n.count
            == (LineCount::Text {
                added: 0,
                deleted: 1
            })));
    let staged = parse_numstat(include_bytes!("fixtures/staged.numstat"))?;
    assert!(staged.iter().any(|n| n.path == b"new name.txt"
        && n.original_path.as_deref() == Some(b"old name.txt".as_slice())
        && n.count
            == (LineCount::Text {
                added: 0,
                deleted: 0
            })));
    Ok(())
}
#[test]
fn raw_paths_are_not_lossy_or_split_on_whitespace() -> Result<(), ParseError> {
    let s = parse_status(b"# branch.oid (initial)\0# branch.head main\0? a\t\n\xff.txt\0")?;
    assert_eq!(s.entries[0].path, b"a\t\n\xff.txt");
    let changes = parse_changes(b"C75\0a\t\n\xff.txt\0new file\0")?;
    assert_eq!(
        changes[0].original_path.as_deref(),
        Some(b"a\t\n\xff.txt".as_slice())
    );
    let stats = parse_numstat(b"2\t3\ta\t\n\xff.txt\0")?;
    assert_eq!(stats[0].path, b"a\t\n\xff.txt");
    Ok(())
}
#[test]
fn unknown_tracking_is_not_zero_and_headers_can_extend() -> Result<(), ParseError> {
    let s = parse_status(
        b"# branch.oid (initial)\0# branch.head main\0# future\0# branch.upstream missing\0",
    )?;
    let t = s.tracking.ok_or(ParseError::Header)?;
    assert_eq!((t.ahead, t.behind), (None, None));
    let s = parse_status(b"# branch.oid (initial)\0# branch.head main\0# branch.upstream missing\0# branch.ab +? -?\0")?;
    let t = s.tracking.ok_or(ParseError::Header)?;
    assert_eq!((t.ahead, t.behind), (None, None));
    Ok(())
}
#[test]
fn malformed_or_truncated_captures_fail_closed() {
    assert_eq!(parse_status(b""), Err(ParseError::Header));
    assert_eq!(
        parse_status(b"# branch.oid (initial)\0# branch.head main"),
        Err(ParseError::Framing)
    );
    assert_eq!(
        parse_status(b"# branch.oid (initial)\0# branch.head main\0# branch.head other\0"),
        Err(ParseError::Duplicate)
    );
    assert_eq!(
        parse_status(b"# branch.oid (initial)\0# branch.head main\0# branch.ab +0 -0\0"),
        Err(ParseError::Header)
    );
    assert_eq!(
        parse_status(b"# branch.oid bad\0# branch.head main\0"),
        Err(ParseError::ObjectId)
    );
    assert_eq!(parse_changes(b"R100\0old\0"), Err(ParseError::Framing));
    assert_eq!(parse_changes(b"R101\0old\0new\0"), Err(ParseError::Number));
    assert_eq!(parse_changes(b"X\0file\0"), Err(ParseError::Status));
    assert_eq!(parse_numstat(b"1\t-\tfile\0"), Err(ParseError::Number));
    assert_eq!(parse_numstat(b"1\t1\t\0old\0"), Err(ParseError::Framing));
}
#[test]
fn malformed_path_rejected_not_normalized() {
    for input in [
        b"A\0../file\0".as_slice(),
        b"A\0/file\0",
        b"A\0a//b\0",
        b"A\0\0",
    ] {
        assert_eq!(parse_changes(input), Err(ParseError::Path));
    }
    assert_eq!(parse_changes(b"R100\0same\0same\0"), Err(ParseError::Path));
}
#[test]
fn captures_and_record_counts_bounded() {
    assert_eq!(
        parse_status(&vec![0; MAX_BYTES + 1]),
        Err(ParseError::Limit)
    );
    let data = b"A\0file\0".repeat(MAX_RECORDS + 1);
    assert_eq!(parse_changes(&data), Err(ParseError::Limit));
}
#[test]
fn empty_diff_not_missing_status() -> Result<(), ParseError> {
    assert!(parse_changes(b"")?.is_empty());
    assert!(parse_numstat(b"")?.is_empty());
    assert_eq!(parse_status(b""), Err(ParseError::Header));
    Ok(())
}
#[test]
fn sha256_head_and_submodule_state_are_preserved() -> Result<(), ParseError> {
    let id = "a".repeat(64);
    let data = format!(
        "# branch.oid {id}\0# branch.head main\0\x31 .M SCMU 160000 160000 160000 {id} {id} module\0"
    );
    let status = parse_status(data.as_bytes())?;
    assert_eq!(status.head, Head::Commit(id));
    let sub = status.entries[0].submodule.ok_or(ParseError::Record)?;
    assert!(sub.commit_changed && sub.tracked_dirty && sub.untracked_dirty);
    Ok(())
}
