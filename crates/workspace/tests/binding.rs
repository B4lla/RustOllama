#![allow(clippy::unwrap_used, clippy::expect_used)]
use ai_workspace::{FolderBindings, FolderOrigin, GitHead, ProjectSessions, inspect_git_root};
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
