#![allow(clippy::unwrap_used, clippy::expect_used)]
use ai_workspace::{Error, MAX_FILE, Workspace, digest};
use std::{fs, path::PathBuf};

struct Fixture {
    _temp: tempfile::TempDir,
    root: PathBuf,
    control: PathBuf,
}
impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let base = fs::canonicalize(temp.path()).unwrap();
        let root = base.join("project");
        let control = base.join("control");
        fs::create_dir(&root).unwrap();
        fs::create_dir(&control).unwrap();
        fs::create_dir(root.join("src")).unwrap();
        fs::write(root.join("src/file.txt"), "uno\r\ndos café\r\ndos\r\n").unwrap();
        Self {
            _temp: temp,
            root,
            control,
        }
    }
    fn open(&self) -> Workspace {
        Workspace::open(&self.root, &self.control).unwrap()
    }
    fn file(&self) -> PathBuf {
        self.root.join("src/file.txt")
    }
}
#[test]
fn read_range_and_full_hash() {
    let f = Fixture::new();
    let w = f.open();
    let view = w.read("src/file.txt", 5, 3).unwrap();
    assert_eq!(view.text, "dos");
    assert_eq!(view.sha256, digest(&fs::read(f.file()).unwrap()));
    assert!(matches!(
        w.read("src/file.txt", 12, 1),
        Err(Error::Unsupported)
    ));
}
#[test]
fn search_has_offsets_and_truncation() {
    let f = Fixture::new();
    let w = f.open();
    let hits = w.search("src/file.txt", "dos", 1).unwrap();
    assert_eq!(hits.matches.len(), 1);
    assert_eq!(hits.matches[0].line, 2);
    assert_eq!(hits.matches[0].byte_offset, 5);
    assert!(hits.truncated);
    assert!(!w.search("src/file.txt", "dos", 2).unwrap().truncated);
}
#[test]
fn denies_traversal_and_ambiguous_names() {
    let f = Fixture::new();
    let w = f.open();
    for path in [
        "../outside",
        "src/../file.txt",
        "/etc/passwd",
        "src\\file.txt",
        "C:/file",
        "src//file.txt",
        "src/NUL.txt",
        "src/COM¹.txt",
        "src/foo:stream",
        "src/foo.",
        "src/foo ",
    ] {
        assert!(
            matches!(w.read(path, 0, 1), Err(Error::UnsafePath)),
            "{path}"
        );
    }
}
#[test]
fn excludes_secrets_and_build_paths() {
    let f = Fixture::new();
    let w = f.open();
    fs::write(f.root.join(".env"), "fake secret").unwrap();
    fs::write(f.root.join("private.PEM"), "fixture").unwrap();
    fs::create_dir(f.root.join("node_modules")).unwrap();
    for path in [
        ".env",
        "private.PEM",
        ".git/config",
        "node_modules/a",
        "src/.hidden",
    ] {
        assert!(matches!(w.read(path, 0, 1), Err(Error::Excluded)), "{path}");
    }
    let listed = w.list(None).unwrap();
    assert_eq!(listed.entries.len(), 1);
    assert_eq!(listed.skipped, 3);
}
#[test]
fn refuses_nested_control() {
    let f = Fixture::new();
    assert!(matches!(
        Workspace::open(&f.root, &f.root.join("src")),
        Err(Error::UnsafePath)
    ));
}
#[test]
fn refuses_second_cooperative_lock() {
    let f = Fixture::new();
    let first = f.open();
    assert!(matches!(
        Workspace::open(&f.root, &f.control),
        Err(Error::Busy)
    ));
    drop(first);
    assert!(Workspace::open(&f.root, &f.control).is_ok());
}
#[test]
fn replacement_and_rollback_preserve_exact_bytes() {
    let f = Fixture::new();
    let w = f.open();
    let old = fs::read(f.file()).unwrap();
    let replacement = b"edited\r\n";
    let result = w
        .replace("src/file.txt", &digest(&old), replacement)
        .unwrap();
    assert_eq!(fs::read(f.file()).unwrap(), replacement);
    assert_eq!(result.after, digest(replacement));
    let other = w.rollback(&result.checkpoint).unwrap();
    assert_eq!(fs::read(f.file()).unwrap(), old);
    w.rollback(&other.checkpoint).unwrap();
    assert_eq!(fs::read(f.file()).unwrap(), replacement);
}
#[test]
fn stale_hash_does_not_create_checkpoint_or_overwrite() {
    let f = Fixture::new();
    let w = f.open();
    let old = fs::read(f.file()).unwrap();
    assert!(matches!(
        w.replace("src/file.txt", &digest(b"stale"), b"new"),
        Err(Error::Conflict)
    ));
    assert_eq!(fs::read(f.file()).unwrap(), old);
    assert_eq!(fs::read_dir(&f.control).unwrap().count(), 1);
}
#[test]
fn rollback_refuses_later_human_change() {
    let f = Fixture::new();
    let w = f.open();
    let edit = w
        .replace(
            "src/file.txt",
            &digest(&fs::read(f.file()).unwrap()),
            b"agent",
        )
        .unwrap();
    fs::write(f.file(), b"human").unwrap();
    assert!(matches!(w.rollback(&edit.checkpoint), Err(Error::Conflict)));
    assert_eq!(fs::read(f.file()).unwrap(), b"human");
}
#[test]
fn corrupted_checkpoint_is_rejected() {
    let f = Fixture::new();
    let w = f.open();
    let edit = w
        .replace(
            "src/file.txt",
            &digest(&fs::read(f.file()).unwrap()),
            b"agent",
        )
        .unwrap();
    fs::write(f.control.join(format!("{}.json", edit.checkpoint)), b"{} ").unwrap();
    assert!(matches!(
        w.rollback(&edit.checkpoint),
        Err(Error::InvalidCheckpoint)
    ));
    assert_eq!(fs::read(f.file()).unwrap(), b"agent");
}
#[test]
fn checkpoint_bound_to_source_root() {
    let f = Fixture::new();
    let w = f.open();
    let edit = w
        .replace(
            "src/file.txt",
            &digest(&fs::read(f.file()).unwrap()),
            b"agent",
        )
        .unwrap();
    drop(w);
    let other = f.root.with_file_name("another");
    fs::create_dir(&other).unwrap();
    let w = Workspace::open(&other, &f.control).unwrap();
    assert!(matches!(
        w.rollback(&edit.checkpoint),
        Err(Error::InvalidCheckpoint)
    ));
}
#[test]
fn rejects_binary_and_oversize() {
    let f = Fixture::new();
    let w = f.open();
    fs::write(f.root.join("binary"), b"a\0b").unwrap();
    assert!(matches!(w.read("binary", 0, 1), Err(Error::Unsupported)));
    fs::write(f.root.join("big"), vec![b'a'; MAX_FILE + 1]).unwrap();
    assert!(matches!(w.read("big", 0, 1), Err(Error::Limit)));
    let old = fs::read(f.file()).unwrap();
    assert!(matches!(
        w.replace("src/file.txt", &digest(&old), b"a\0"),
        Err(Error::Unsupported)
    ));
}
#[cfg(unix)]
#[test]
fn refuses_symlinks_and_hardlinks() {
    use std::os::unix::fs::symlink;
    let f = Fixture::new();
    let w = f.open();
    let outside = f.root.with_file_name("outside.txt");
    fs::write(&outside, b"private fixture").unwrap();
    symlink(&outside, f.root.join("alias")).unwrap();
    fs::hard_link(&outside, f.root.join("hard")).unwrap();
    assert!(matches!(w.read("alias", 0, 1), Err(Error::UnsafePath)));
    assert!(matches!(w.read("hard", 0, 1), Err(Error::UnsafePath)));
    symlink(&f.root, f.root.with_file_name("root-alias")).unwrap();
    assert!(matches!(
        Workspace::open(&f.root.with_file_name("root-alias"), &f.control),
        Err(Error::UnsafePath)
    ));
}
