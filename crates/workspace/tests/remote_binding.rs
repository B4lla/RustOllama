#![allow(clippy::unwrap_used, clippy::expect_used)]
use ai_workspace::{
    CloneAuthority, CloneRecoveryReview, CloneRequest, CloneReview, Error, FolderBindings,
    FolderOrigin, ProjectSessions, RemoteCloner, Result, WorktreeRecoveryState,
};
use std::{fs, path::PathBuf};

struct Fixture {
    _dir: tempfile::TempDir,
    registry: PathBuf,
    request: CloneRequest,
}
impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let base = fs::canonicalize(dir.path()).unwrap();
        let registry = base.join("registry");
        let control = base.join("control");
        fs::create_dir(&registry).unwrap();
        fs::create_dir(&control).unwrap();
        let request = CloneRequest {
            workspace_id: "w".into(),
            project_id: "p".into(),
            remote: "https://github.com/example/repo.git".into(),
            destination: base.join("repo"),
            control,
            commit_oid: "a".repeat(40),
        };
        Self {
            _dir: dir,
            registry,
            request,
        }
    }
    fn store(&self) -> FolderBindings {
        FolderBindings::open(&self.registry).unwrap()
    }
}

#[derive(Default)]
struct Host {
    calls: usize,
    partial: bool,
    wrong_oid: bool,
    uncertain: bool,
    no_artifacts: bool,
}
impl RemoteCloner for Host {
    fn clone_detached(&mut self, review: &CloneReview) -> Result<()> {
        self.calls += 1;
        if self.no_artifacts {
            return Err(Error::Conflict);
        }
        let r = &review.request;
        fs::create_dir(&r.destination)?;
        if self.partial {
            return Err(Error::Conflict);
        }
        fs::create_dir(r.destination.join(".git"))?;
        let oid = if self.wrong_oid {
            "b".repeat(40)
        } else {
            r.commit_oid.clone()
        };
        fs::write(r.destination.join(".git/HEAD"), oid)?;
        fs::write(r.destination.join("file"), "fixture")?;
        if self.uncertain {
            return Err(Error::Conflict);
        }
        Ok(())
    }
}
#[derive(Default)]
struct Authority {
    calls: usize,
    deny: bool,
}
impl CloneAuthority for Authority {
    fn verify_quiescent(&mut self, _: &CloneRecoveryReview) -> Result<()> {
        self.calls += 1;
        if self.deny {
            Err(Error::Conflict)
        } else {
            Ok(())
        }
    }
}

#[test]
fn clone_review_then_host_and_register_exact_commit() {
    let f = Fixture::new();
    let mut store = f.store();
    let review = store.review_clone(&f.request).unwrap();
    assert!(!f.request.destination.exists());
    let mut host = Host::default();
    assert!(store.clone_project(&review, false, &mut host).is_err());
    let mut tampered = review.clone();
    tampered.request.remote = "https://gitlab.com/example/repo.git".into();
    assert!(store.clone_project(&tampered, true, &mut host).is_err());
    assert_eq!(host.calls, 0);
    let b = store.clone_project(&review, true, &mut host).unwrap();
    assert_eq!(b.origin, FolderOrigin::ExistingGit);
    assert_eq!(host.calls, 1);
    assert!(!f.registry.join("remote-clone-intent.json").exists());
    let mut sessions = ProjectSessions::default();
    store.reopen("w", "p", &mut sessions).unwrap();
    assert_eq!(
        sessions
            .project_mut("p")
            .unwrap()
            .open_buffer("file")
            .unwrap()
            .text,
        "fixture"
    );
}

#[test]
fn rejects_unsafe_remote_syntax() {
    let f = Fixture::new();
    let store = f.store();
    for remote in [
        "http://github.com/a/b",
        "file:///tmp/repo",
        "ext::command",
        "git@github.com:a/b",
        "https://user:token@github.com/a/b",
        "https://github.com:443/a/b",
        "https://github.com/a/b?token=secret",
        "https://github.com/a/b#ref",
        "https://github.com/a/%2e%2e/b",
        "https://github.com/a/../b",
        "https://github.com/a//b",
        "https://127.0.0.1/a/b",
        "https://[::1]/a/b",
        "https://github.com/a/-b",
        "https://github.com/a/b/",
    ] {
        let mut request = f.request.clone();
        request.remote = remote.into();
        assert!(store.review_clone(&request).is_err(), "{remote}");
    }
}

#[test]
fn rejects_stale_registry_and_destination_without_invoking_host() {
    let f = Fixture::new();
    let mut store = f.store();
    let review = store.review_clone(&f.request).unwrap();
    fs::create_dir(&f.request.destination).unwrap();
    let mut host = Host::default();
    assert!(store.clone_project(&review, true, &mut host).is_err());
    fs::remove_dir(&f.request.destination).unwrap();
    let root = f.request.destination.with_file_name("other");
    let control = root.with_file_name("other-control");
    fs::create_dir(&root).unwrap();
    fs::create_dir(&control).unwrap();
    let b = store
        .review("w", "other", &root, &control, FolderOrigin::Folder)
        .unwrap();
    store.register(&b, true).unwrap();
    assert!(store.clone_project(&review, true, &mut host).is_err());
    assert_eq!(host.calls, 0);
}

#[test]
fn uncertain_clone_is_recovered_after_reopen_only_with_authority() {
    let f = Fixture::new();
    let mut store = f.store();
    let review = store.review_clone(&f.request).unwrap();
    assert!(
        store
            .clone_project(
                &review,
                true,
                &mut Host {
                    uncertain: true,
                    ..Host::default()
                }
            )
            .is_err()
    );
    drop(store);
    let mut store = f.store();
    let recovery = store.review_clone_recovery().unwrap();
    assert_eq!(recovery.state, WorktreeRecoveryState::ReadyToAdopt);
    let mut authority = Authority {
        deny: true,
        ..Authority::default()
    };
    assert!(
        store
            .recover_clone(&recovery, true, &mut authority)
            .is_err()
    );
    assert!(store.get("p").is_err());
    authority.deny = false;
    store
        .recover_clone(&recovery, true, &mut authority)
        .unwrap()
        .unwrap();
    assert!(store.get("p").is_ok());
    assert!(!f.registry.join("remote-clone-intent.json").exists());
}

#[test]
fn partial_or_wrong_commit_never_registers() {
    for partial in [true, false] {
        let f = Fixture::new();
        let mut store = f.store();
        let review = store.review_clone(&f.request).unwrap();
        let mut host = Host {
            partial,
            wrong_oid: !partial,
            ..Host::default()
        };
        assert!(store.clone_project(&review, true, &mut host).is_err());
        let recovery = store.review_clone_recovery().unwrap();
        assert_eq!(recovery.state, WorktreeRecoveryState::Partial);
        let mut authority = Authority::default();
        assert!(
            store
                .recover_clone(&recovery, true, &mut authority)
                .is_err()
        );
        assert_eq!(authority.calls, 0);
        assert!(f.request.destination.is_dir());
        assert!(store.get("p").is_err());
    }
}

#[test]
fn empty_intent_can_be_abandoned_but_not_automatically_replayed() {
    let f = Fixture::new();
    let mut store = f.store();
    let review = store.review_clone(&f.request).unwrap();
    let mut host = Host {
        no_artifacts: true,
        ..Host::default()
    };
    assert!(store.clone_project(&review, true, &mut host).is_err());
    assert!(store.clone_project(&review, true, &mut host).is_err());
    assert_eq!(host.calls, 1);
    let recovery = store.review_clone_recovery().unwrap();
    assert_eq!(recovery.state, WorktreeRecoveryState::NoArtifacts);
    assert!(
        store
            .recover_clone(&recovery, true, &mut Authority::default())
            .unwrap()
            .is_none()
    );
    assert!(store.review_clone(&f.request).is_ok());
}

#[test]
fn wrong_or_corrupt_intent_blocks_new_operations() {
    let f = Fixture::new();
    let mut store = f.store();
    let review = store.review_clone(&f.request).unwrap();
    assert!(
        store
            .clone_project(
                &review,
                true,
                &mut Host {
                    no_artifacts: true,
                    ..Host::default()
                }
            )
            .is_err()
    );
    let path = f.registry.join("remote-clone-intent.json");
    fs::write(&path, "broken").unwrap();
    assert!(store.review_clone_recovery().is_err());
    assert!(store.review_clone(&f.request).is_err());
    assert_eq!(fs::read(path).unwrap(), b"broken");
}

#[test]
fn worktree_intent_blocks_clone_review() {
    let f = Fixture::new();
    let store = f.store();
    fs::write(f.registry.join("worktree-create-intent.json"), "pending").unwrap();
    assert!(store.review_clone(&f.request).is_err());
}

#[test]
fn clone_intent_blocks_worktree_review() {
    let f = Fixture::new();
    let store = f.store();
    fs::write(f.registry.join("remote-clone-intent.json"), "pending").unwrap();
    let req = ai_workspace::WorktreeCreateRequest {
        workspace_id: "w".into(),
        source_project_id: "missing".into(),
        project_id: "q".into(),
        destination: f.request.destination.clone(),
        control: f.request.control.clone(),
        commit_oid: "a".repeat(40),
    };
    assert!(store.review_worktree_creation(&req).is_err());
}
