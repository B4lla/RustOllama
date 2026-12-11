#![allow(clippy::unwrap_used, clippy::expect_used)]
use ai_workspace::{
    FolderBindings, FolderOrigin, GitHead, ProjectSessions, inspect_git_root, inspect_git_worktree,
};
use std::{fs, path::PathBuf};

struct Fixture {
    _d: tempfile::TempDir,
    registry: PathBuf,
    root: PathBuf,
    control: PathBuf,
}
impl Fixture {
    fn new() -> Self {
        let d = tempfile::tempdir().unwrap();
        let p = fs::canonicalize(d.path()).unwrap();
        let registry = p.join("registry");
        let root = p.join("root");
        let control = p.join("control");
        for x in [&registry, &root, &control] {
            fs::create_dir(x).unwrap();
        }
        fs::write(root.join("a"), "hello").unwrap();
        Self {
            _d: d,
            registry,
            root,
            control,
        }
    }
    fn store(&self) -> FolderBindings {
        FolderBindings::open(&self.registry).unwrap()
    }
    fn git(&self, head: &str) {
        fs::create_dir_all(self.root.join(".git")).unwrap();
        fs::write(self.root.join(".git/HEAD"), head).unwrap();
    }
}

#[test]
fn register_reopen_and_detach_without_removing_source() {
    let f = Fixture::new();
    let mut store = f.store();
    let review = store
        .review("w", "p", &f.root, &f.control, FolderOrigin::Folder)
        .unwrap();
    assert!(store.list().is_empty());
    assert!(store.register(&review, false).is_err());
    store.register(&review, true).unwrap();
    drop(store);
    let mut store = f.store();
    assert_eq!(store.list().len(), 1);
    let mut sessions = ProjectSessions::default();
    assert!(store.reopen("other", "p", &mut sessions).is_err());
    store.reopen("w", "p", &mut sessions).unwrap();
    let revision = store.revision().unwrap();
    assert!(store.detach("p", &revision, &sessions, true).is_err());
    sessions.close("p", false).unwrap();
    store.detach("p", &revision, &sessions, true).unwrap();
    assert!(store.list().is_empty());
    assert_eq!(fs::read(f.root.join("a")).unwrap(), b"hello");
}

#[test]
fn second_registry_lock_is_rejected() {
    let f = Fixture::new();
    let _store = f.store();
    assert!(FolderBindings::open(&f.registry).is_err());
}

#[test]
fn registry_revision_invalidates_previous_approval() {
    let f = Fixture::new();
    let g = Fixture::new();
    let mut store = f.store();
    let a = store
        .review("w", "p", &f.root, &f.control, FolderOrigin::Folder)
        .unwrap();
    let b = store
        .review("w", "q", &g.root, &g.control, FolderOrigin::Folder)
        .unwrap();
    store.register(&a, true).unwrap();
    assert!(store.register(&b, true).is_err());
    assert!(
        store
            .review("w", "q", &f.root, &g.control, FolderOrigin::Folder)
            .is_err()
    );
}

#[test]
fn import_existing_git_reads_head_without_config_or_execution() {
    let f = Fixture::new();
    f.git("ref: refs/heads/main\n");
    fs::write(f.root.join(".git/config"), "not parsed").unwrap();
    let mut store = f.store();
    let review = store
        .review("w", "p", &f.root, &f.control, FolderOrigin::ExistingGit)
        .unwrap();
    assert_eq!(
        review.git.as_ref().unwrap().head,
        GitHead::Symbolic {
            reference: "refs/heads/main".into()
        }
    );
    store.register(&review, true).unwrap();
    let mut sessions = ProjectSessions::default();
    store.reopen("w", "p", &mut sessions).unwrap();
    assert_eq!(
        sessions
            .project_mut("p")
            .unwrap()
            .open_buffer("a")
            .unwrap()
            .text,
        "hello"
    );
    assert!(
        sessions
            .project_mut("p")
            .unwrap()
            .open_buffer(".git/config")
            .is_err()
    );
}

#[test]
fn git_head_change_requires_new_review() {
    let f = Fixture::new();
    f.git("ref: refs/heads/main\n");
    let mut store = f.store();
    let review = store
        .review("w", "p", &f.root, &f.control, FolderOrigin::ExistingGit)
        .unwrap();
    f.git("ref: refs/heads/other\n");
    assert!(store.register(&review, true).is_err());
    let review = store
        .review("w", "p", &f.root, &f.control, FolderOrigin::ExistingGit)
        .unwrap();
    store.register(&review, true).unwrap();
}

#[test]
fn detached_head_and_invalid_references() {
    let f = Fixture::new();
    let oid = "a".repeat(40);
    f.git(&format!("{oid}\n"));
    assert_eq!(
        inspect_git_root(&f.root).unwrap().head,
        GitHead::Detached { oid }
    );
    for head in [
        "ref: refs/heads/../bad\n",
        "ref: refs/heads/x.lock\n",
        "ref: refs/heads/a b\n",
        "gitdir: ../other\n",
        "bad",
    ] {
        f.git(head);
        assert!(inspect_git_root(&f.root).is_err());
    }
}

#[test]
fn linked_gitdir_is_not_followed() {
    let f = Fixture::new();
    fs::write(f.root.join(".git"), "gitdir: ../elsewhere\n").unwrap();
    assert!(inspect_git_root(&f.root).is_err());
}

#[test]
fn malformed_registry_does_not_get_overwritten() {
    let f = Fixture::new();
    let path = f.registry.join("folder-bindings.json");
    fs::write(&path, "{bad").unwrap();
    assert!(FolderBindings::open(&f.registry).is_err());
    assert_eq!(fs::read(path).unwrap(), b"{bad");
}

#[test]
fn registry_drift_before_persist_is_rejected() {
    let f = Fixture::new();
    let mut store = f.store();
    let review = store
        .review("w", "p", &f.root, &f.control, FolderOrigin::Folder)
        .unwrap();
    let path = f.registry.join("folder-bindings.json");
    fs::write(&path, "{bad").unwrap();
    assert!(store.register(&review, true).is_err());
    assert_eq!(fs::read(path).unwrap(), b"{bad");
}

#[test]
fn invalid_ids_and_overlapping_registry_or_control_rejected() {
    let f = Fixture::new();
    let store = f.store();
    assert!(
        store
            .review("../w", "p", &f.root, &f.control, FolderOrigin::Folder)
            .is_err()
    );
    assert!(
        store
            .review("w", "p", &f.root, &f.root, FolderOrigin::Folder)
            .is_err()
    );
    assert!(
        store
            .review("w", "p", &f.registry, &f.control, FolderOrigin::Folder)
            .is_err()
    );
}

#[cfg(unix)]
#[test]
fn symlink_git_head_is_not_followed() {
    let f = Fixture::new();
    fs::create_dir(f.root.join(".git")).unwrap();
    std::os::unix::fs::symlink(f.root.join("a"), f.root.join(".git/HEAD")).unwrap();
    assert!(inspect_git_root(&f.root).is_err());
}

// A standard linked-worktree layout, with absolute forward/back pointers.
// No Git binary or network is needed for these fixtures.
fn worktree(f: &Fixture) -> PathBuf {
    let base = f.root.parent().unwrap();
    let admin = base.join("main/.git/worktrees/linked");
    fs::create_dir_all(&admin).unwrap();
    fs::write(
        f.root.join(".git"),
        format!("gitdir: {}\n", admin.display()),
    )
    .unwrap();
    fs::write(
        admin.join("gitdir"),
        format!("{}\n", f.root.join(".git").display()),
    )
    .unwrap();
    fs::write(admin.join("commondir"), "../..\n").unwrap();
    fs::write(admin.join("HEAD"), "ref: refs/heads/feature\n").unwrap();
    admin
}

#[test]
fn linked_worktree_import_persists_explicit_admin_and_reopens() {
    let f = Fixture::new();
    let admin = worktree(&f);
    let mut store = f.store();
    let review = store
        .review_worktree("w", "p", &f.root, &f.control, &admin)
        .unwrap();
    assert_eq!(
        review.git.as_ref().unwrap().head,
        GitHead::Symbolic {
            reference: "refs/heads/feature".into()
        }
    );
    assert_eq!(review.binding.origin, FolderOrigin::ExistingGitWorktree);
    assert_eq!(
        review.binding.worktree_admin.as_deref(),
        Some(admin.as_path())
    );
    assert!(store.register(&review, false).is_err());
    store.register(&review, true).unwrap();
    drop(store);
    let store = f.store();
    let mut sessions = ProjectSessions::default();
    store.reopen("w", "p", &mut sessions).unwrap();
    let p = sessions.project_mut("p").unwrap();
    assert_eq!(p.open_buffer("a").unwrap().text, "hello");
    assert!(p.open_buffer(".git").is_err());
}

#[test]
fn linked_worktree_cannot_use_unapproved_pointer() {
    let f = Fixture::new();
    let admin = worktree(&f);
    fs::write(f.root.join(".git"), "gitdir: ../outside\n").unwrap();
    assert!(inspect_git_worktree(&f.root, &admin).is_err());
    fs::write(
        f.root.join(".git"),
        format!("gitdir: {}\n", admin.with_file_name("other").display()),
    )
    .unwrap();
    assert!(inspect_git_worktree(&f.root, &admin).is_err());
    assert!(
        f.store()
            .review(
                "w",
                "p",
                &f.root,
                &f.control,
                FolderOrigin::ExistingGitWorktree
            )
            .is_err()
    );
}

#[test]
fn linked_worktree_rejects_bad_backlink_and_commondir() {
    let f = Fixture::new();
    let admin = worktree(&f);
    fs::write(
        admin.join("gitdir"),
        format!("{}\n", f.root.join("other").display()),
    )
    .unwrap();
    assert!(inspect_git_worktree(&f.root, &admin).is_err());
    fs::write(
        admin.join("gitdir"),
        format!("{}\n", f.root.join(".git").display()),
    )
    .unwrap();
    fs::write(admin.join("commondir"), "../../../elsewhere\n").unwrap();
    assert!(inspect_git_worktree(&f.root, &admin).is_err());
}

#[test]
fn linked_worktree_head_drift_invalidates_registration() {
    let f = Fixture::new();
    let admin = worktree(&f);
    let mut store = f.store();
    let r = store
        .review_worktree("w", "p", &f.root, &f.control, &admin)
        .unwrap();
    fs::write(admin.join("HEAD"), format!("{}\n", "a".repeat(40))).unwrap();
    assert!(store.register(&r, true).is_err());
    let fresh = store
        .review_worktree("w", "p", &f.root, &f.control, &admin)
        .unwrap();
    store.register(&fresh, true).unwrap();
    let mut sessions = ProjectSessions::default();
    fs::write(admin.join("gitdir"), "invalid\n").unwrap();
    assert!(store.reopen("w", "p", &mut sessions).is_err());
}

#[test]
fn linked_worktree_admin_cannot_overlap_writable_control() {
    let f = Fixture::new();
    let admin = worktree(&f);
    let store = f.store();
    assert!(
        store
            .review_worktree("w", "p", &f.root, admin.parent().unwrap(), &admin)
            .is_err()
    );
}

#[test]
fn standard_binding_retains_v1_serialization_without_admin() {
    let f = Fixture::new();
    let mut store = f.store();
    let r = store
        .review("w", "p", &f.root, &f.control, FolderOrigin::Folder)
        .unwrap();
    assert!(r.binding.worktree_admin.is_none());
    store.register(&r, true).unwrap();
    let raw = fs::read_to_string(f.registry.join("folder-bindings.json")).unwrap();
    assert!(!raw.contains("worktree_admin"));
    drop(store);
    assert!(f.store().get("p").unwrap().worktree_admin.is_none());
}

#[cfg(unix)]
#[test]
fn linked_worktree_rejects_symlink_admin_and_head() {
    let f = Fixture::new();
    let admin = worktree(&f);
    let alias = admin.with_file_name("alias");
    std::os::unix::fs::symlink(&admin, &alias).unwrap();
    assert!(inspect_git_worktree(&f.root, &alias).is_err());
    fs::remove_file(admin.join("HEAD")).unwrap();
    std::os::unix::fs::symlink(f.root.join("a"), admin.join("HEAD")).unwrap();
    assert!(inspect_git_worktree(&f.root, &admin).is_err());
}

fn relative_worktree(f: &Fixture) -> PathBuf {
    let admin = worktree(f);
    fs::write(
        f.root.join(".git"),
        "gitdir: ../main/.git/worktrees/linked\n",
    )
    .unwrap();
    fs::write(admin.join("gitdir"), "../../../../root/.git\n").unwrap();
    admin
}

#[test]
fn relative_worktree_can_register_and_reopen() {
    let f = Fixture::new();
    let admin = relative_worktree(&f);
    let mut store = f.store();
    let review = store
        .review_worktree("w", "relative", &f.root, &f.control, &admin)
        .unwrap();
    assert_eq!(
        review.git.as_ref().unwrap().head,
        GitHead::Symbolic {
            reference: "refs/heads/feature".into()
        }
    );
    store.register(&review, true).unwrap();
    drop(store);
    let store = f.store();
    let mut sessions = ProjectSessions::default();
    store.reopen("w", "relative", &mut sessions).unwrap();
    assert_eq!(
        sessions
            .project_mut("relative")
            .unwrap()
            .open_buffer("a")
            .unwrap()
            .text,
        "hello"
    );
}

#[test]
fn relative_worktree_accepts_optional_dot_and_mixed_absolute_pointer() {
    let f = Fixture::new();
    let admin = relative_worktree(&f);
    fs::write(
        f.root.join(".git"),
        "gitdir: ./../main/.git/worktrees/linked\r\n",
    )
    .unwrap();
    assert!(inspect_git_worktree(&f.root, &admin).is_ok());
    fs::write(
        admin.join("gitdir"),
        format!("{}\n", f.root.join(".git").display()),
    )
    .unwrap();
    assert!(inspect_git_worktree(&f.root, &admin).is_ok());
}

#[test]
fn relative_worktree_refuses_detours_and_nonmatching_paths() {
    let f = Fixture::new();
    let admin = relative_worktree(&f);
    for marker in [
        "../main/.git/worktrees/other",
        "../main/.git/worktrees/unknown/../linked",
        "../main/./.git/worktrees/linked",
        "../main//.git/worktrees/linked",
        "../../main/.git/worktrees/linked",
        "../main/.git/worktrees/linked/.",
        "C:main/.git/worktrees/linked",
    ] {
        fs::write(f.root.join(".git"), format!("gitdir: {marker}\n")).unwrap();
        assert!(inspect_git_worktree(&f.root, &admin).is_err(), "{marker}");
    }
    fs::write(
        f.root.join(".git"),
        "gitdir: ../main/.git/worktrees/linked\n",
    )
    .unwrap();
    fs::write(admin.join("gitdir"), "../../../../root/elsewhere/../.git\n").unwrap();
    assert!(inspect_git_worktree(&f.root, &admin).is_err());
}

#[cfg(unix)]
#[test]
fn relative_pointer_never_follows_symlink_detour() {
    let f = Fixture::new();
    let admin = relative_worktree(&f);
    let alias = f.root.parent().unwrap().join("alias");
    std::os::unix::fs::symlink(f.root.parent().unwrap().join("main"), &alias).unwrap();
    fs::write(
        f.root.join(".git"),
        "gitdir: ../alias/.git/worktrees/linked\n",
    )
    .unwrap();
    assert!(inspect_git_worktree(&f.root, &admin).is_err());
}

#[cfg(windows)]
#[test]
fn relative_worktree_accepts_windows_separators() {
    let f = Fixture::new();
    let admin = relative_worktree(&f);
    fs::write(
        f.root.join(".git"),
        r"gitdir: ..\main\.git\worktrees\linked",
    )
    .unwrap();
    fs::write(admin.join("gitdir"), r"..\..\..\..\root\.git").unwrap();
    fs::write(admin.join("commondir"), r"..\..").unwrap();
    assert!(inspect_git_worktree(&f.root, &admin).is_ok());
}

#[test]
fn entire_common_git_directory_is_protected_from_control_and_registry() {
    let f = Fixture::new();
    let admin = relative_worktree(&f);
    let common = admin.parent().unwrap().parent().unwrap();
    let control = common.join("control");
    fs::create_dir(&control).unwrap();
    let store = f.store();
    assert!(
        store
            .review_worktree("w", "p", &f.root, &control, &admin)
            .is_err()
    );
    let other = FolderBindings::open(&control).unwrap();
    assert!(
        other
            .review_worktree("w", "p", &f.root, &f.control, &admin)
            .is_err()
    );
}

#[test]
fn registering_worktree_protects_common_git_directory_from_later_bindings() {
    let f = Fixture::new();
    let admin = relative_worktree(&f);
    let common = admin.parent().unwrap().parent().unwrap();
    let mut store = f.store();
    let review = store
        .review_worktree("w", "p", &f.root, &f.control, &admin)
        .unwrap();
    store.register(&review, true).unwrap();
    let other = f.root.parent().unwrap().join("other");
    let bad_control = common.join("control");
    fs::create_dir(&other).unwrap();
    fs::create_dir(&bad_control).unwrap();
    assert!(
        store
            .review("w", "q", &other, &bad_control, FolderOrigin::Folder)
            .is_err()
    );
    let safe_control = f.root.parent().unwrap().join("safe-control");
    fs::create_dir(&safe_control).unwrap();
    assert!(
        store
            .review("w", "q", &bad_control, &safe_control, FolderOrigin::Folder)
            .is_err()
    );
    let main = common.parent().unwrap();
    fs::write(common.join("HEAD"), "ref: refs/heads/main\n").unwrap();
    let r = store
        .review("w", "main", main, &safe_control, FolderOrigin::ExistingGit)
        .unwrap();
    store.register(&r, true).unwrap();
    drop(store);
    assert_eq!(f.store().list().len(), 2);
}

#[test]
fn existing_control_inside_common_git_blocks_worktree_registration() {
    let f = Fixture::new();
    let admin = relative_worktree(&f);
    let common = admin.parent().unwrap().parent().unwrap();
    let other = f.root.parent().unwrap().join("other");
    let bad_control = common.join("control");
    fs::create_dir(&other).unwrap();
    fs::create_dir(&bad_control).unwrap();
    let mut store = f.store();
    let r = store
        .review("w", "q", &other, &bad_control, FolderOrigin::Folder)
        .unwrap();
    store.register(&r, true).unwrap();
    assert!(
        store
            .review_worktree("w", "p", &f.root, &f.control, &admin)
            .is_err()
    );
}

// The creator fixture only writes metadata. It is not a Git process,
// supervisor, authorization or evidence of real checkout compatibility.
struct CreateFixture {
    _dir: tempfile::TempDir,
    registry: PathBuf,
    source: PathBuf,
    source_control: PathBuf,
    destination: PathBuf,
    control: PathBuf,
}
impl CreateFixture {
    fn new() -> Self {
        let d = tempfile::tempdir().unwrap();
        let base = fs::canonicalize(d.path()).unwrap();
        let registry = base.join("registry");
        let source = base.join("source");
        let source_control = base.join("source-control");
        let destination = base.join("task");
        let control = base.join("control");
        for p in [&registry, &source, &source_control, &control] {
            fs::create_dir(p).unwrap();
        }
        fs::create_dir(source.join(".git")).unwrap();
        fs::write(source.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        fs::write(source.join("a"), "source edits").unwrap();
        Self {
            _dir: d,
            registry,
            source,
            source_control,
            destination,
            control,
        }
    }
    fn store(&self) -> FolderBindings {
        let mut store = FolderBindings::open(&self.registry).unwrap();
        let r = store
            .review(
                "w",
                "source",
                &self.source,
                &self.source_control,
                FolderOrigin::ExistingGit,
            )
            .unwrap();
        store.register(&r, true).unwrap();
        store
    }
    fn request(&self) -> ai_workspace::WorktreeCreateRequest {
        ai_workspace::WorktreeCreateRequest {
            workspace_id: "w".into(),
            source_project_id: "source".into(),
            project_id: "task".into(),
            destination: self.destination.clone(),
            control: self.control.clone(),
            commit_oid: "a".repeat(40),
        }
    }
}

#[derive(Default)]
struct Creator {
    calls: usize,
    fail: bool,
    wrong_head: bool,
    move_source_head: bool,
}
impl ai_workspace::WorktreeCreator for Creator {
    fn create_detached(
        &mut self,
        r: &ai_workspace::WorktreeCreateReview,
    ) -> ai_workspace::Result<()> {
        self.calls += 1;
        fs::create_dir(&r.request.destination)?;
        if self.fail {
            return Err(ai_workspace::Error::Conflict);
        }
        fs::create_dir_all(&r.expected_admin)?;
        fs::write(
            r.request.destination.join(".git"),
            format!("gitdir: {}\n", r.expected_admin.display()),
        )?;
        fs::write(
            r.expected_admin.join("gitdir"),
            format!("{}\n", r.request.destination.join(".git").display()),
        )?;
        fs::write(r.expected_admin.join("commondir"), "../..\n")?;
        let oid = if self.wrong_head {
            "b".repeat(40)
        } else {
            r.request.commit_oid.clone()
        };
        fs::write(r.expected_admin.join("HEAD"), format!("{oid}\n"))?;
        fs::write(r.request.destination.join("a"), "checkout fixture")?;
        if self.move_source_head {
            fs::write(r.source_root.join(".git/HEAD"), "ref: refs/heads/other\n")?;
        }
        Ok(())
    }
}

#[test]
fn worktree_creation_review_is_read_only_and_binds_exact_commit() {
    let f = CreateFixture::new();
    let mut store = f.store();
    let req = f.request();
    let review = store.review_worktree_creation(&req).unwrap();
    assert!(!f.destination.exists());
    assert!(!review.expected_admin.exists());
    let mut creator = Creator::default();
    assert!(store.create_worktree(&review, false, &mut creator).is_err());
    let mut tampered = review.clone();
    tampered.request.commit_oid = "b".repeat(40);
    assert!(
        store
            .create_worktree(&tampered, true, &mut creator)
            .is_err()
    );
    assert_eq!(creator.calls, 0);
    let b = store.create_worktree(&review, true, &mut creator).unwrap();
    assert_eq!(creator.calls, 1);
    assert_eq!(b.origin, FolderOrigin::ExistingGitWorktree);
    assert_eq!(b.worktree_admin.as_ref(), Some(&review.expected_admin));
    assert_eq!(fs::read(f.source.join("a")).unwrap(), b"source edits");
    assert_eq!(
        fs::read(f.source.join(".git/HEAD")).unwrap(),
        b"ref: refs/heads/main\n"
    );
    let mut sessions = ProjectSessions::default();
    store.reopen("w", "source", &mut sessions).unwrap();
    store.reopen("w", "task", &mut sessions).unwrap();
    assert_eq!(
        sessions
            .project_mut("task")
            .unwrap()
            .open_buffer("a")
            .unwrap()
            .text,
        "checkout fixture"
    );
    assert!(store.create_worktree(&review, true, &mut creator).is_err());
    assert_eq!(creator.calls, 1);
}

#[test]
fn worktree_creation_refuses_existing_destination_or_admin() {
    let f = CreateFixture::new();
    let mut store = f.store();
    let review = store.review_worktree_creation(&f.request()).unwrap();
    let mut creator = Creator::default();
    fs::create_dir(&f.destination).unwrap();
    assert!(store.create_worktree(&review, true, &mut creator).is_err());
    fs::remove_dir(&f.destination).unwrap();
    fs::create_dir_all(&review.expected_admin).unwrap();
    assert!(store.create_worktree(&review, true, &mut creator).is_err());
    assert_eq!(creator.calls, 0);
}

#[test]
fn worktree_creation_refuses_invalid_oid_scope_and_nested_destinations() {
    let f = CreateFixture::new();
    let store = f.store();
    let mut req = f.request();
    for oid in [
        "HEAD".to_owned(),
        "0".repeat(40),
        "-bad".into(),
        "A".repeat(40),
    ] {
        req.commit_oid = oid;
        assert!(store.review_worktree_creation(&req).is_err());
    }
    req = f.request();
    req.workspace_id = "other".into();
    assert!(store.review_worktree_creation(&req).is_err());
    req = f.request();
    req.destination = f.source.join("nested");
    assert!(store.review_worktree_creation(&req).is_err());
    req.destination = f.destination.with_file_name("-option");
    assert!(store.review_worktree_creation(&req).is_err());
}

#[test]
fn worktree_creation_refuses_stale_source_head() {
    let f = CreateFixture::new();
    let mut store = f.store();
    let review = store.review_worktree_creation(&f.request()).unwrap();
    fs::write(f.source.join(".git/HEAD"), "ref: refs/heads/other\n").unwrap();
    let mut creator = Creator::default();
    assert!(store.create_worktree(&review, true, &mut creator).is_err());
    assert_eq!(creator.calls, 0);
}

#[test]
fn failed_creation_keeps_artifacts_without_binding_or_retry() {
    let f = CreateFixture::new();
    let mut store = f.store();
    let review = store.review_worktree_creation(&f.request()).unwrap();
    let mut creator = Creator {
        fail: true,
        ..Creator::default()
    };
    assert!(store.create_worktree(&review, true, &mut creator).is_err());
    assert!(f.destination.exists());
    assert!(store.get("task").is_err());
    assert!(store.create_worktree(&review, true, &mut creator).is_err());
    assert_eq!(creator.calls, 1);
}

#[test]
fn wrong_detached_head_is_not_registered() {
    let f = CreateFixture::new();
    let mut store = f.store();
    let review = store.review_worktree_creation(&f.request()).unwrap();
    let mut creator = Creator {
        wrong_head: true,
        ..Creator::default()
    };
    assert!(store.create_worktree(&review, true, &mut creator).is_err());
    assert!(store.get("task").is_err());
    assert!(review.expected_admin.is_dir());
}

#[test]
fn source_head_drift_during_creation_is_not_registered() {
    let f = CreateFixture::new();
    let mut store = f.store();
    let review = store.review_worktree_creation(&f.request()).unwrap();
    let mut creator = Creator {
        move_source_head: true,
        ..Creator::default()
    };
    assert!(store.create_worktree(&review, true, &mut creator).is_err());
    assert!(store.get("task").is_err());
    assert!(f.destination.is_dir());
}

#[cfg(unix)]
#[test]
fn creation_refuses_symlinked_worktrees_container() {
    let f = CreateFixture::new();
    let store = f.store();
    std::os::unix::fs::symlink(&f.control, f.source.join(".git/worktrees")).unwrap();
    assert!(store.review_worktree_creation(&f.request()).is_err());
}

// These fixtures simulate an independent host decision; they do not
// demonstrate real process fencing or checkout verification.
#[derive(Default)]
struct RecoveryAuthority {
    calls: usize,
    deny: bool,
}
impl ai_workspace::WorktreeRecoveryAuthority for RecoveryAuthority {
    fn verify_quiescent(
        &mut self,
        _: &ai_workspace::WorktreeRecoveryReview,
    ) -> ai_workspace::Result<()> {
        self.calls += 1;
        if self.deny {
            Err(ai_workspace::Error::Conflict)
        } else {
            Ok(())
        }
    }
}

struct UncertainCreator {
    artifacts: bool,
}
impl ai_workspace::WorktreeCreator for UncertainCreator {
    fn create_detached(
        &mut self,
        r: &ai_workspace::WorktreeCreateReview,
    ) -> ai_workspace::Result<()> {
        if self.artifacts {
            let mut creator = Creator::default();
            ai_workspace::WorktreeCreator::create_detached(&mut creator, r)?;
        }
        Err(ai_workspace::Error::Conflict)
    }
}

#[test]
fn durable_worktree_intent_survives_reopen_and_adopts_complete_artifacts() {
    use ai_workspace::WorktreeRecoveryState;
    let f = CreateFixture::new();
    let mut store = f.store();
    let creation = store.review_worktree_creation(&f.request()).unwrap();
    let mut creator = UncertainCreator { artifacts: true };
    assert!(
        store
            .create_worktree(&creation, true, &mut creator)
            .is_err()
    );
    assert!(store.get("task").is_err());
    drop(store);
    let mut store = FolderBindings::open(&f.registry).unwrap();
    let review = store.review_worktree_recovery().unwrap();
    assert_eq!(review.state, WorktreeRecoveryState::ReadyToAdopt);
    assert_eq!(review.creation, creation);
    let mut authority = RecoveryAuthority::default();
    assert!(
        store
            .recover_worktree(&review, false, &mut authority)
            .is_err()
    );
    assert_eq!(authority.calls, 0);
    authority.deny = true;
    assert!(
        store
            .recover_worktree(&review, true, &mut authority)
            .is_err()
    );
    assert!(store.get("task").is_err());
    authority.deny = false;
    let binding = store
        .recover_worktree(&review, true, &mut authority)
        .unwrap()
        .unwrap();
    assert_eq!(binding.root, f.destination);
    assert_eq!(
        fs::read(f.destination.join("a")).unwrap(),
        b"checkout fixture"
    );
    assert!(store.review_worktree_recovery().is_err());
    assert!(
        store
            .recover_worktree(&review, true, &mut authority)
            .is_err()
    );
}

#[test]
fn missing_artifacts_require_explicit_abandonment_before_retry() {
    use ai_workspace::WorktreeRecoveryState;
    let f = CreateFixture::new();
    let mut store = f.store();
    let creation = store.review_worktree_creation(&f.request()).unwrap();
    assert!(
        store
            .create_worktree(&creation, true, &mut UncertainCreator { artifacts: false })
            .is_err()
    );
    assert!(store.review_worktree_creation(&f.request()).is_err());
    let review = store.review_worktree_recovery().unwrap();
    assert_eq!(review.state, WorktreeRecoveryState::NoArtifacts);
    let mut authority = RecoveryAuthority::default();
    assert!(
        store
            .recover_worktree(&review, true, &mut authority)
            .unwrap()
            .is_none()
    );
    assert!(store.review_worktree_creation(&f.request()).is_ok());
    assert!(!f.destination.exists());
}

#[test]
fn partial_artifacts_are_preserved_and_cannot_be_adopted() {
    use ai_workspace::WorktreeRecoveryState;
    let f = CreateFixture::new();
    let mut store = f.store();
    let creation = store.review_worktree_creation(&f.request()).unwrap();
    let mut creator = Creator {
        fail: true,
        ..Creator::default()
    };
    assert!(
        store
            .create_worktree(&creation, true, &mut creator)
            .is_err()
    );
    let review = store.review_worktree_recovery().unwrap();
    assert_eq!(review.state, WorktreeRecoveryState::Partial);
    let mut authority = RecoveryAuthority::default();
    assert!(
        store
            .recover_worktree(&review, true, &mut authority)
            .is_err()
    );
    assert_eq!(authority.calls, 0);
    assert!(f.destination.exists());
    assert!(store.review_worktree_creation(&f.request()).is_err());
}

#[test]
fn recovery_refuses_stale_review_and_wrong_head() {
    let f = CreateFixture::new();
    let mut store = f.store();
    let creation = store.review_worktree_creation(&f.request()).unwrap();
    assert!(
        store
            .create_worktree(&creation, true, &mut UncertainCreator { artifacts: true })
            .is_err()
    );
    let review = store.review_worktree_recovery().unwrap();
    fs::write(creation.expected_admin.join("HEAD"), "b".repeat(40)).unwrap();
    let mut authority = RecoveryAuthority::default();
    assert!(
        store
            .recover_worktree(&review, true, &mut authority)
            .is_err()
    );
    assert_eq!(authority.calls, 0);
    assert!(store.get("task").is_err());
    assert!(f.destination.is_dir());
}

#[test]
fn already_registered_result_can_acknowledge_without_duplicate_binding() {
    use ai_workspace::WorktreeRecoveryState;
    let f = CreateFixture::new();
    let mut store = f.store();
    let creation = store.review_worktree_creation(&f.request()).unwrap();
    assert!(
        store
            .create_worktree(&creation, true, &mut UncertainCreator { artifacts: true })
            .is_err()
    );
    // Simulate the durable binding having been published before intent cleanup.
    let r = store
        .review_worktree(
            "w",
            "task",
            &f.destination,
            &f.control,
            &creation.expected_admin,
        )
        .unwrap();
    store.register(&r, true).unwrap();
    let recovery = store.review_worktree_recovery().unwrap();
    assert_eq!(recovery.state, WorktreeRecoveryState::AlreadyRegistered);
    let before = store.revision().unwrap();
    store
        .recover_worktree(&recovery, true, &mut RecoveryAuthority::default())
        .unwrap();
    assert_eq!(store.revision().unwrap(), before);
    assert_eq!(store.list().len(), 2);
    assert!(store.review_worktree_recovery().is_err());
}

#[test]
fn corrupt_intent_is_not_overwritten_or_removed() {
    let f = CreateFixture::new();
    let mut store = f.store();
    let creation = store.review_worktree_creation(&f.request()).unwrap();
    assert!(
        store
            .create_worktree(&creation, true, &mut UncertainCreator { artifacts: false })
            .is_err()
    );
    let path = f.registry.join("worktree-create-intent.json");
    fs::write(&path, "corrupt").unwrap();
    assert!(store.review_worktree_recovery().is_err());
    assert!(store.review_worktree_creation(&f.request()).is_err());
    assert_eq!(fs::read(path).unwrap(), b"corrupt");
}

#[test]
fn successful_creation_clears_durable_intent() {
    let f = CreateFixture::new();
    let mut store = f.store();
    let creation = store.review_worktree_creation(&f.request()).unwrap();
    store
        .create_worktree(&creation, true, &mut Creator::default())
        .unwrap();
    assert!(!f.registry.join("worktree-create-intent.json").exists());
    assert!(store.get("task").is_ok());
}

#[test]
fn recovery_approval_invalidated_by_registry_change() {
    let f = CreateFixture::new();
    let mut store = f.store();
    let creation = store.review_worktree_creation(&f.request()).unwrap();
    assert!(
        store
            .create_worktree(&creation, true, &mut UncertainCreator { artifacts: true })
            .is_err()
    );
    let old = store.review_worktree_recovery().unwrap();
    let other = f.source.parent().unwrap().join("other");
    let control = other.with_file_name("other-control");
    fs::create_dir(&other).unwrap();
    fs::create_dir(&control).unwrap();
    let r = store
        .review("w", "other", &other, &control, FolderOrigin::Folder)
        .unwrap();
    store.register(&r, true).unwrap();
    let mut authority = RecoveryAuthority::default();
    assert!(store.recover_worktree(&old, true, &mut authority).is_err());
    assert_eq!(authority.calls, 0);
    let fresh = store.review_worktree_recovery().unwrap();
    store
        .recover_worktree(&fresh, true, &mut authority)
        .unwrap();
    assert_eq!(store.list().len(), 3);
}
