#![cfg(feature = "workspace-attachments-lab")]
#![allow(clippy::unwrap_used, clippy::expect_used)]
use ai_context_engine::{
    Scope, attachment_draft as d, attachment_journal as j, persistent_retrieval as p,
    retrieval::{Chunking, Label, Limits, content_hash},
    workspace_attachments as w,
};
use ai_domain::{ConversationId, OwnerId, WorkspaceId};
use ai_workspace::Workspace;
use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
use std::fs;
fn scope(n: &str) -> Scope {
    Scope {
        owner: OwnerId::parse("owner").unwrap(),
        workspace: WorkspaceId::parse("ws").unwrap(),
        project: None,
        conversation: ConversationId::parse(n).unwrap(),
    }
}
fn label(n: &str) -> Label {
    Label::parse(n).unwrap()
}
fn limits() -> w::Limits {
    w::Limits {
        files: 8,
        file_bytes: 128,
        total_bytes: 512,
    }
}
fn fixture() -> (tempfile::TempDir, Workspace) {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("root");
    let control = temp.path().join("control");
    fs::create_dir(&root).unwrap();
    fs::create_dir(&control).unwrap();
    fs::create_dir(root.join("src")).unwrap();
    fs::write(root.join("src/a.rs"), "fn alpha() {}").unwrap();
    fs::write(root.join("src/b.rs"), "fn beta() {}").unwrap();
    fs::write(root.join("src/.env"), "secret").unwrap();
    fs::write(root.join("src/raw.bin"), [0, 1, 2]).unwrap();
    let workspace = Workspace::open(&root, &control).unwrap();
    (temp, workspace)
}
async fn journal(temp: &tempfile::TempDir, s: &Scope) -> j::Journal {
    let conn = SqliteConnection::connect_with(
        &SqliteConnectOptions::new()
            .filename(temp.path().join("journal.sqlite"))
            .create_if_missing(true),
    )
    .await
    .unwrap();
    j::Journal::create(conn, s.clone(), 16).await.unwrap()
}
#[test]
fn explicit_folder_listing_filters_and_never_admits_children() {
    let (_temp, ws) = fixture();
    let s = scope("chat");
    let session = w::Session::new(
        &ws,
        s.clone(),
        1,
        label("workspace"),
        [1; 32],
        limits(),
        true,
    )
    .unwrap();
    let dir = session
        .directory(
            &s,
            1,
            [1; 32],
            Some(&label("src")),
            |r| r.is_some_and(|r| !r.as_str().ends_with("b.rs")),
            || true,
            || false,
        )
        .unwrap();
    assert_eq!(
        dir.entries
            .iter()
            .map(|e| e.relative.as_str())
            .collect::<Vec<_>>(),
        vec!["src/a.rs", "src/raw.bin"]
    );
    assert_eq!(dir.omitted, 2);
    assert_eq!(
        session
            .directory(
                &s,
                1,
                [1; 32],
                Some(&label("src")),
                |_| false,
                || true,
                || false
            )
            .err(),
        Some(w::Error::Denied)
    );
    assert_eq!(
        session
            .directory(&s, 2, [1; 32], None, |_| true, || true, || false)
            .err(),
        Some(w::Error::Stale)
    );
}
#[test]
fn real_file_capture_requires_both_path_and_hash_approval() {
    let (_temp, ws) = fixture();
    let s = scope("chat");
    let session = w::Session::new(
        &ws,
        s.clone(),
        1,
        label("workspace"),
        [1; 32],
        limits(),
        true,
    )
    .unwrap();
    let name = label("src/a.rs");
    assert_eq!(
        session
            .capture(
                &s,
                1,
                [1; 32],
                &name,
                None,
                |_| false,
                |_| true,
                || true,
                || false
            )
            .err(),
        Some(w::Error::Denied)
    );
    assert_eq!(
        session
            .capture(
                &s,
                1,
                [1; 32],
                &name,
                None,
                |_| true,
                |_| false,
                || true,
                || false
            )
            .err(),
        Some(w::Error::Denied)
    );
    assert_eq!(
        session
            .capture(
                &s,
                1,
                [1; 32],
                &name,
                Some([2; 32]),
                |_| true,
                |_| true,
                || true,
                || false
            )
            .err(),
        Some(w::Error::Stale)
    );
    let c = session
        .capture(
            &s,
            1,
            [1; 32],
            &name,
            None,
            |_| true,
            |_| true,
            || true,
            || false,
        )
        .unwrap();
    assert_eq!(c.source().label, label("workspace/src/a.rs"));
    assert_eq!(c.source().hash, content_hash(b"fn alpha() {}"));
    assert_eq!(c.candidate().media, d::Media::Text);
    assert!(
        session
            .capture(
                &s,
                1,
                [1; 32],
                &label("src/raw.bin"),
                None,
                |_| true,
                |_| true,
                || true,
                || false
            )
            .is_err()
    );
    assert_eq!(
        session
            .capture(
                &scope("other"),
                1,
                [1; 32],
                &name,
                None,
                |_| true,
                |_| true,
                || true,
                || false
            )
            .err(),
        Some(w::Error::Denied)
    );
}
#[tokio::test]
async fn materialization_respects_revocation() {
    let (temp, ws) = fixture();
    let s = scope("chat");
    let mut log = journal(&temp, &s).await;
    let session = w::Session::new(
        &ws,
        s.clone(),
        1,
        label("workspace"),
        [1; 32],
        limits(),
        true,
    )
    .unwrap();
    let c = session
        .capture(
            &s,
            1,
            [1; 32],
            &label("src/a.rs"),
            None,
            |_| true,
            |_| true,
            || true,
            || false,
        )
        .unwrap();
    assert!(
        session
            .materialize(&c, &mut log, 0, |_| true, || true, || false)
            .await
            .is_ok()
    );
    let (r, _) = log.revoke(&s, 0, c.source(), true).await.unwrap();
    assert_eq!(
        session
            .materialize(&c, &mut log, r, |_| true, || true, || false)
            .await
            .err(),
        Some(w::Error::Journal(j::Error::Denied))
    );
}
fn review(s: &Scope, captures: &[w::Captured]) -> (d::Draft, d::Reviewed) {
    let model = d::Model {
        binding: [2; 32],
        verified_local_vision: false,
    };
    let mut draft = d::Draft::new(s.clone(), 1, model, 512).unwrap();
    let mut t = draft
        .refresh(
            s,
            draft.token(),
            1,
            model,
            captures.iter().map(w::Captured::candidate).collect(),
        )
        .unwrap();
    for c in captures {
        t = draft
            .choose(s, t, c.relative(), d::Intent::LocalIndex)
            .unwrap();
    }
    let reviewed = draft.review(s, t).unwrap();
    (draft, reviewed)
}
async fn db(s: &Scope) -> p::IndexDb {
    p::IndexDb::create(
        SqliteConnection::connect("sqlite::memory:").await.unwrap(),
        s.clone(),
        Limits {
            source_bytes: 128,
            index_bytes: 512,
            chunk_bytes: 64,
            chunk_lines: 4,
            sources: 8,
            chunks: 16,
        },
    )
    .await
    .unwrap()
}
#[tokio::test]
async fn selected_real_files_index_atomically_and_leave_unselected_intact() {
    let (temp, ws) = fixture();
    let s = scope("chat");
    let mut log = journal(&temp, &s).await;
    let mut db = db(&s).await;
    let session = w::Session::new(
        &ws,
        s.clone(),
        1,
        label("workspace"),
        [1; 32],
        limits(),
        true,
    )
    .unwrap();
    let cap = |name: &str| {
        session
            .capture(
                &s,
                1,
                [1; 32],
                &label(name),
                None,
                |_| true,
                |_| true,
                || true,
                || false,
            )
            .unwrap()
    };
    let files = vec![cap("src/a.rs"), cap("src/b.rs")];
    let (d, r) = review(&s, &files);
    let mode = p::IndexMode::Text(Chunking::SplitLongLines);
    let applied = session
        .index_selected(
            &d,
            r,
            &files,
            &mut log,
            0,
            &mut db,
            0,
            mode,
            |_| true,
            || true,
            || false,
        )
        .await
        .unwrap();
    assert_eq!((applied.inserted(), applied.revision()), (2, 1));
    let files = vec![cap("src/a.rs")];
    let (d, r) = review(&s, &files);
    let applied = session
        .index_selected(
            &d,
            r,
            &files,
            &mut log,
            0,
            &mut db,
            1,
            mode,
            |_| true,
            || true,
            || false,
        )
        .await
        .unwrap();
    assert_eq!(
        (applied.unchanged(), applied.withdrawn(), applied.revision()),
        (1, 0, 1)
    );
    assert_eq!(db.inventory(&s, 1).await.unwrap().len(), 2);
}
#[tokio::test]
async fn changed_file_and_revoked_file_abort_entire_index_batch() {
    let (temp, ws) = fixture();
    let s = scope("chat");
    let mut log = journal(&temp, &s).await;
    let mut db = db(&s).await;
    let session = w::Session::new(
        &ws,
        s.clone(),
        1,
        label("workspace"),
        [1; 32],
        limits(),
        true,
    )
    .unwrap();
    let cap = |name: &str| {
        session
            .capture(
                &s,
                1,
                [1; 32],
                &label(name),
                None,
                |_| true,
                |_| true,
                || true,
                || false,
            )
            .unwrap()
    };
    let files = vec![cap("src/a.rs"), cap("src/b.rs")];
    let (d, r) = review(&s, &files);
    fs::write(temp.path().join("root/src/b.rs"), "fn changed() {}").unwrap();
    let mode = p::IndexMode::Text(Chunking::SplitLongLines);
    assert_eq!(
        session
            .index_selected(
                &d,
                r,
                &files,
                &mut log,
                0,
                &mut db,
                0,
                mode,
                |_| true,
                || true,
                || false
            )
            .await
            .err(),
        Some(w::Error::Stale)
    );
    assert!(db.inventory(&s, 0).await.unwrap().is_empty());
    let files = vec![cap("src/a.rs"), cap("src/b.rs")];
    let (d, r) = review(&s, &files);
    let (rev, _) = log.revoke(&s, 0, files[1].source(), true).await.unwrap();
    assert_eq!(
        session
            .index_selected(
                &d,
                r,
                &files,
                &mut log,
                rev,
                &mut db,
                0,
                mode,
                |_| true,
                || true,
                || false
            )
            .await
            .err(),
        Some(w::Error::Journal(j::Error::Denied))
    );
    assert!(db.inventory(&s, 0).await.unwrap().is_empty());
}

#[test]
fn recursive_listing_is_explicit_bounded_and_excludes_denied_subtrees() {
    let (temp, ws) = fixture();
    let s = scope("chat");
    fs::create_dir(temp.path().join("root/src/nested")).unwrap();
    fs::write(temp.path().join("root/src/nested/c.rs"), "fn gamma() {}").unwrap();
    let session = w::Session::new(
        &ws,
        s.clone(),
        1,
        label("workspace"),
        [1; 32],
        limits(),
        true,
    )
    .unwrap();
    let walk = w::WalkLimits {
        depth: 2,
        directories: 2,
        entries: 16,
    };
    let tree = session
        .walk(
            &s,
            1,
            [1; 32],
            &label("src"),
            walk,
            |_| true,
            || true,
            || false,
        )
        .unwrap();
    assert_eq!(tree.directories, 2);
    assert!(
        tree.files
            .iter()
            .any(|e| e.relative == label("src/nested/c.rs"))
    );
    let tree = session
        .walk(
            &s,
            1,
            [1; 32],
            &label("src"),
            walk,
            |p| p.is_some_and(|p| p.as_str() != "src/nested"),
            || true,
            || false,
        )
        .unwrap();
    assert_eq!(tree.directories, 1);
    assert!(
        !tree
            .files
            .iter()
            .any(|e| e.relative == label("src/nested/c.rs"))
    );
    assert_eq!(
        session
            .walk(
                &s,
                1,
                [1; 32],
                &label("src"),
                w::WalkLimits { depth: 1, ..walk },
                |_| true,
                || true,
                || false
            )
            .err(),
        Some(w::Error::Capacity)
    );
}
#[test]
fn reference_resolution_uses_exact_paths_lines_and_budget() {
    let (temp, ws) = fixture();
    let s = scope("chat");
    fs::write(temp.path().join("root/src/a.rs"), "α\r\nbeta\nlast").unwrap();
    let session = w::Session::new(
        &ws,
        s.clone(),
        1,
        label("workspace"),
        [1; 32],
        limits(),
        true,
    )
    .unwrap();
    let files = vec![
        session
            .capture(
                &s,
                1,
                [1; 32],
                &label("src/a.rs"),
                None,
                |_| true,
                |_| true,
                || true,
                || false,
            )
            .unwrap(),
    ];
    let target = w::Target::Lines {
        file: label("src/a.rs"),
        first: 2,
        last: 2,
    };
    let plan = session
        .resolve(&[target.clone()], &files, 16, |_| true, || false)
        .unwrap();
    assert_eq!(plan.bytes(), 5);
    assert_eq!(plan.fragments()[0].range(), 4..9);
    assert_eq!(
        session
            .resolve(&[target.clone()], &files, 4, |_| true, || false)
            .err(),
        Some(w::Error::Capacity)
    );
    assert_eq!(
        session
            .resolve(
                &[target, w::Target::Folder(label("src"))],
                &files,
                64,
                |_| true,
                || false
            )
            .err(),
        Some(w::Error::Invalid)
    );
    assert_eq!(
        session
            .resolve(
                &[w::Target::Folder(label("sr"))],
                &files,
                64,
                |_| true,
                || false
            )
            .err(),
        Some(w::Error::Invalid)
    );
    assert_eq!(
        session
            .resolve(
                &[w::Target::File(label("src/a.rs"))],
                &files,
                64,
                |_| false,
                || false
            )
            .err(),
        Some(w::Error::Denied)
    );
}
fn ref_review(s: &Scope, captures: &[w::Captured]) -> (d::Draft, d::Reviewed) {
    let model = d::Model {
        binding: [2; 32],
        verified_local_vision: false,
    };
    let mut draft = d::Draft::new(s.clone(), 1, model, 512).unwrap();
    let mut t = draft
        .refresh(
            s,
            draft.token(),
            1,
            model,
            captures.iter().map(w::Captured::candidate).collect(),
        )
        .unwrap();
    for c in captures {
        t = draft
            .choose(s, t, c.relative(), d::Intent::Reference)
            .unwrap();
    }
    let reviewed = draft.review(s, t).unwrap();
    (draft, reviewed)
}
#[tokio::test]
async fn reviewed_folder_references_commit_atomically_and_can_be_detached_by_source() {
    use ai_context_engine::{
        Activity, Binding, Budget, Ledger, attachment_context as c, attachment_lifecycle as life,
    };
    use ai_domain::EvidenceId;
    let (temp, ws) = fixture();
    let s = scope("chat");
    let mut log = journal(&temp, &s).await;
    let session = w::Session::new(
        &ws,
        s.clone(),
        1,
        label("workspace"),
        [1; 32],
        limits(),
        true,
    )
    .unwrap();
    let cap = |name: &str| {
        session
            .capture(
                &s,
                1,
                [1; 32],
                &label(name),
                None,
                |_| true,
                |_| true,
                || true,
                || false,
            )
            .unwrap()
    };
    let files = vec![cap("src/a.rs"), cap("src/b.rs")];
    let mut reg = life::Registry::new(s.clone(), 8).unwrap();
    for f in &files {
        reg.register(&s, reg.epoch(), f.source().clone(), true)
            .unwrap();
    }
    let mut ledger = Ledger::new(
        s.clone(),
        Binding {
            model: [1; 32],
            tokenizer: [2; 32],
            template_and_tools: [3; 32],
        },
        Budget {
            window: 1024,
            output_reserve: 128,
            margin: 32,
        },
        vec![],
    )
    .unwrap();
    let make_plan = || {
        session
            .resolve(
                &[w::Target::Folder(label("src"))],
                &files,
                64,
                |_| true,
                || false,
            )
            .unwrap()
    };
    let (d, r) = ref_review(&s, &files);
    let before = ledger.current().fingerprint();
    let receipts = session
        .attach_references(
            make_plan(),
            &d,
            r,
            &files,
            &mut log,
            0,
            &reg,
            &mut ledger,
            before,
            Activity::Idle,
            EvidenceId::parse("review").unwrap(),
            |_| true,
            || true,
            || false,
        )
        .await
        .unwrap();
    assert_eq!(receipts.len(), 2);
    assert_eq!(ledger.current().active().len(), 2);
    let ticket = reg.revoke(&s, reg.epoch(), files[0].source()).unwrap();
    let now = ledger.current().fingerprint();
    assert!(
        c::detach(
            &mut ledger,
            now,
            &reg,
            &ticket,
            &receipts[0],
            Activity::Idle
        )
        .unwrap()
    );
    assert_eq!(ledger.current().active().len(), 1);
    let (d, r) = ref_review(&s, &files);
    let now = ledger.current().fingerprint();
    assert!(
        session
            .attach_references(
                make_plan(),
                &d,
                r,
                &files,
                &mut log,
                0,
                &reg,
                &mut ledger,
                now,
                Activity::Idle,
                EvidenceId::parse("review").unwrap(),
                |_| true,
                || true,
                || false
            )
            .await
            .is_err()
    );
    assert_eq!(ledger.current().fingerprint(), now);
}
#[tokio::test]
async fn changed_reference_never_partially_commits() {
    use ai_context_engine::{Activity, Binding, Budget, Ledger, attachment_lifecycle as life};
    use ai_domain::EvidenceId;
    let (temp, ws) = fixture();
    let s = scope("chat");
    let mut log = journal(&temp, &s).await;
    let session = w::Session::new(
        &ws,
        s.clone(),
        1,
        label("workspace"),
        [1; 32],
        limits(),
        true,
    )
    .unwrap();
    let cap = |name: &str| {
        session
            .capture(
                &s,
                1,
                [1; 32],
                &label(name),
                None,
                |_| true,
                |_| true,
                || true,
                || false,
            )
            .unwrap()
    };
    let files = vec![cap("src/a.rs"), cap("src/b.rs")];
    let mut reg = life::Registry::new(s.clone(), 8).unwrap();
    for f in &files {
        reg.register(&s, reg.epoch(), f.source().clone(), true)
            .unwrap();
    }
    let plan = session
        .resolve(
            &[w::Target::Folder(label("src"))],
            &files,
            64,
            |_| true,
            || false,
        )
        .unwrap();
    let (d, r) = ref_review(&s, &files);
    let mut ledger = Ledger::new(
        s.clone(),
        Binding {
            model: [1; 32],
            tokenizer: [2; 32],
            template_and_tools: [3; 32],
        },
        Budget {
            window: 1024,
            output_reserve: 128,
            margin: 32,
        },
        vec![],
    )
    .unwrap();
    let before = ledger.current().fingerprint();
    fs::write(temp.path().join("root/src/b.rs"), "fn changed() {}").unwrap();
    assert_eq!(
        session
            .attach_references(
                plan,
                &d,
                r,
                &files,
                &mut log,
                0,
                &reg,
                &mut ledger,
                before,
                Activity::Idle,
                EvidenceId::parse("review").unwrap(),
                |_| true,
                || true,
                || false
            )
            .await
            .err(),
        Some(w::Error::Stale)
    );
    assert_eq!(ledger.current().fingerprint(), before);
    assert!(ledger.current().active().is_empty());
}
