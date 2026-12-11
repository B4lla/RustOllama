#![allow(clippy::unwrap_used,clippy::expect_used)]
use ai_model_store::shared::{SharedCas,Scope,Limits};
use ai_workspace::{Workspace,ProjectSessions};
use ai_workspace_cas::{
    capture_workspace, capture_session, capture_workspace_metadata, capture_session_metadata,
    review, restore, inspect, audit, audit_materialized, compare, workspace_changes_since,
    session_changes_since, CaptureOptions, MAX_OBJECTS,
};
use std::{fs,path::PathBuf};
use tokio::runtime::Builder;

struct Fixture {
    _d:tempfile::TempDir, cas:PathBuf, root:PathBuf, control:PathBuf, target:PathBuf,
}
impl Fixture {
    fn new()->Self {
        let d=tempfile::tempdir().unwrap();
        let p=fs::canonicalize(d.path()).unwrap();
        let cas=p.join("cas");let root=p.join("source");let control=p.join("control");
        fs::create_dir(&cas).unwrap();fs::create_dir_all(root.join("src/empty")).unwrap();
        fs::create_dir(&control).unwrap();
        #[cfg(unix)] {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&cas,fs::Permissions::from_mode(0o700)).unwrap();
        }
        let rt=Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {SharedCas::initialize(&cas).await.unwrap().close().await.unwrap();});
        fs::write(root.join("src/a"),"café\r\n").unwrap();
        fs::write(root.join("copy"),"café\r\n").unwrap();
        fs::write(root.join("binary"),[0,255,1]).unwrap();
        fs::write(root.join(".env"),"excluded").unwrap();
        Self{_d:d,cas,root,control,target:p.join("restored")}
    }
    fn scope(&self)->Scope {
        Scope{owner:"owner".into(),workspace:"w".into(),project:Some("p".into()),conversation:None}
    }
    fn options(&self)->CaptureOptions {
        CaptureOptions{scope:self.scope(),tag:"attempt_1".into(),created_ms:1,
            limits:Limits{max_blob_bytes:8*1024*1024,max_library_bytes:64*1024*1024,free_margin_bytes:0}}
    }
    fn open(&self)->Workspace{Workspace::open(&self.root,&self.control).unwrap()}
}

#[test]
fn durable_capture_reopen_restore_and_retry() {
    let f=Fixture::new();let w=f.open();let rev=w.structure().unwrap().structure_sha256;
    let handle=capture_workspace(&w,&f.cas,f.options(),&rev,true).unwrap();
    let retry=capture_workspace(&w,&f.cas,f.options(),&rev,true).unwrap();
    assert_eq!(handle,retry);
    let r=review(&f.cas,f.scope(),&handle,&f.target).unwrap();assert_eq!(r.excluded,1);
    restore(&f.cas,f.scope(),&handle,&r,true).unwrap();
    assert_eq!(fs::read(f.target.join("src/a")).unwrap(),"café\r\n".as_bytes());
    assert_eq!(fs::read(f.target.join("binary")).unwrap(),[0,255,1]);
    assert!(f.target.join("src/empty").is_dir());
    assert!(!f.target.join(".env").exists());
    assert!(restore(&f.cas,f.scope(),&handle,&r,true).is_err());
}

#[test]
fn wrong_scope_and_forged_handle_fail() {
    let f=Fixture::new();let w=f.open();let rev=w.structure().unwrap().structure_sha256;
    let h=capture_workspace(&w,&f.cas,f.options(),&rev,true).unwrap();
    let mut other=f.scope();other.project=Some("other".into());
    assert!(review(&f.cas,other,&h,&f.target).is_err());
    let mut forged=h.clone();forged.manifest_sha256="a".repeat(64);
    assert!(review(&f.cas,f.scope(),&forged,&f.target).is_err());
    assert!(!f.target.exists());
}

#[test]
fn snapshot_member_limit_is_rejected_before_publication() {
    let f=Fixture::new();
    for i in 0..=MAX_OBJECTS {
        fs::write(f.root.join(format!("unique_{i}")),format!("payload-{i}")).unwrap();
    }
    let w=f.open();let rev=w.structure().unwrap().structure_sha256;
    assert!(capture_workspace(&w,&f.cas,f.options(),&rev,true).is_err());
    let rt=Builder::new_current_thread().enable_all().build().unwrap();
    rt.block_on(async{
        let mut s=SharedCas::open(&f.cas).await.unwrap();
        assert_eq!(s.maintenance_inventory().await.unwrap().live_refs,0);
        s.close().await.unwrap();
    });
}

#[test]
fn dirty_buffers_and_missing_confirmation_fail_before_writing() {
    let f=Fixture::new();let mut sessions=ProjectSessions::default();
    sessions.open_folder("p",&f.root,&f.control).unwrap();
    let p=sessions.project_mut("p").unwrap();
    let b=p.open_buffer("copy").unwrap();p.edit("copy",&b.text_sha256,"unsaved".into()).unwrap();
    let rev=p.structure().unwrap().structure_sha256;
    assert!(capture_session(p,&f.cas,f.options(),&rev,false).is_err());
    assert!(capture_session(p,&f.cas,f.options(),&rev,true).is_err());
}

#[test]
fn released_snapshot_cannot_restore() {
    let f=Fixture::new();let w=f.open();let rev=w.structure().unwrap().structure_sha256;
    let h=capture_workspace(&w,&f.cas,f.options(),&rev,true).unwrap();
    let rt=Builder::new_current_thread().enable_all().build().unwrap();
    rt.block_on(async{
        let mut s=SharedCas::open(&f.cas).await.unwrap();
        let snapshot=s.snapshot(&f.scope(),&h.cas_snapshot_id).await.unwrap();
        s.release_snapshot(&f.scope(),&snapshot,2,true).await.unwrap();
        s.close().await.unwrap();
    });
    assert!(review(&f.cas,f.scope(),&h,&f.target).is_err());
}

fn set_mtime(path: &std::path::Path, seconds: u64) {
    fs::OpenOptions::new().write(true).open(path).unwrap()
        .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(seconds)).unwrap();
}

#[test]
fn metadata_capture_audit_restore_and_compare_use_existing_cas() {
    let f = Fixture::new();
    let w = f.open();
    set_mtime(&f.root.join("copy"), 1_700_000_000);
    let first = capture_workspace_metadata(&w, &f.cas, f.options(),
        &w.review_metadata_checkpoint().unwrap(), true).unwrap();
    let m = inspect(&f.cas, f.scope(), &first).unwrap();
    assert_eq!(m.version, 2);
    assert_eq!(m.id().unwrap(), first.manifest_sha256);
    let a = audit(&f.cas, f.scope(), &first).unwrap();
    assert_eq!(a.unique_objects, 2);
    assert_eq!(a.modified_files, 3);

    set_mtime(&f.root.join("copy"), 1_700_000_002);
    let mut options = f.options();
    options.tag = "attempt_2".into();
    options.created_ms = 2;
    let second = capture_workspace_metadata(&w, &f.cas, options,
        &w.review_metadata_checkpoint().unwrap(), true).unwrap();
    let delta = compare(&f.cas, f.scope(), &first, &second).unwrap();
    assert!(delta.structure.changes.is_empty());
    assert_eq!(delta.files.as_ref().unwrap()[0].path, "copy");
    assert_eq!(workspace_changes_since(&w, &f.cas, f.scope(), &first).unwrap(), delta);

    let r = review(&f.cas, f.scope(), &first, &f.target).unwrap();
    restore(&f.cas, f.scope(), &first, &r, true).unwrap();
    assert_eq!(audit_materialized(&f.cas, f.scope(), &first, &f.target).unwrap(), a);
    set_mtime(&f.target.join("copy"), 1_700_000_004);
    assert!(audit_materialized(&f.cas, f.scope(), &first, &f.target).is_err());
}

#[test]
fn stale_metadata_review_never_writes_cas_references() {
    let f = Fixture::new();
    let w = f.open();
    set_mtime(&f.root.join("copy"), 1_700_000_000);
    let r = w.review_metadata_checkpoint().unwrap();
    set_mtime(&f.root.join("copy"), 1_700_000_002);
    assert!(capture_workspace_metadata(&w, &f.cas, f.options(), &r, true).is_err());
    let rt = Builder::new_current_thread().enable_all().build().unwrap();
    rt.block_on(async {
        let mut cas = SharedCas::open(&f.cas).await.unwrap();
        assert_eq!(cas.maintenance_inventory().await.unwrap().live_refs, 0);
        cas.close().await.unwrap();
    });
}

#[test]
fn session_metadata_capture_blocks_dirty_buffers_but_comparison_is_read_only() {
    let f = Fixture::new();
    let mut sessions = ProjectSessions::default();
    sessions.open_folder("p", &f.root, &f.control).unwrap();
    let p = sessions.project_mut("p").unwrap();
    let r = p.review_metadata_checkpoint().unwrap();
    let h = capture_session_metadata(p, &f.cas, f.options(), &r, true).unwrap();
    let b = p.open_buffer("copy").unwrap();
    p.edit("copy", &b.text_sha256, "unsaved".into()).unwrap();
    let mut options = f.options();
    options.tag = "attempt_2".into();
    options.created_ms = 2;
    assert!(capture_session_metadata(p, &f.cas, options, &r, true).is_err());
    let delta = session_changes_since(p, &f.cas, f.scope(), &h).unwrap();
    assert!(delta.structure.changes.is_empty());
    assert!(delta.files.unwrap().is_empty());
    assert_eq!(p.buffer_view("copy").unwrap().text, "unsaved");
}

#[test]
fn inspection_audit_and_comparison_fail_wrong_scope_or_released_snapshot() {
    let f = Fixture::new();
    let w = f.open();
    let rev = w.structure().unwrap().structure_sha256;
    let h = capture_workspace(&w, &f.cas, f.options(), &rev, true).unwrap();
    let mut other = f.scope();
    other.project = Some("other".into());
    assert!(inspect(&f.cas, other.clone(), &h).is_err());
    assert!(audit(&f.cas, other.clone(), &h).is_err());
    assert!(compare(&f.cas, other, &h, &h).is_err());

    let rt = Builder::new_current_thread().enable_all().build().unwrap();
    rt.block_on(async {
        let mut cas = SharedCas::open(&f.cas).await.unwrap();
        let snapshot = cas.snapshot(&f.scope(), &h.cas_snapshot_id).await.unwrap();
        cas.release_snapshot(&f.scope(), &snapshot, 2, true).await.unwrap();
        cas.close().await.unwrap();
    });
    assert!(inspect(&f.cas, f.scope(), &h).is_err());
    assert!(audit(&f.cas, f.scope(), &h).is_err());
    assert!(compare(&f.cas, f.scope(), &h, &h).is_err());
}

#[test]
fn v3_manifest_roundtrip_and_v1_metadata_coverage() {
    let f = Fixture::new();
    let w = f.open();
    let old = capture_workspace(&w, &f.cas, f.options(), &w.structure().unwrap().structure_sha256, true).unwrap();
    let mut options = f.options();
    options.tag = "attempt_2".into();
    options.created_ms = 2;
    let h = capture_workspace_metadata(&w, &f.cas, options,
        &w.review_tree_metadata_checkpoint().unwrap(), true).unwrap();
    let m = inspect(&f.cas, f.scope(), &h).unwrap();
    assert_eq!(m.version, 3);
    assert_eq!(m.directory_modified.unwrap().len(), 2);
    assert_eq!(audit(&f.cas, f.scope(), &h).unwrap().modified_directories, 2);
    let d = compare(&f.cas, f.scope(), &old, &h).unwrap();
    assert!(d.structure.changes.is_empty());
    assert!(d.files.is_none() && d.directories.is_none());
}

#[cfg(unix)]
#[test]
fn v4_permissions_roundtrip_through_existing_cas() {
    use std::os::unix::fs::PermissionsExt;
    let f = Fixture::new();
    fs::set_permissions(f.root.join("copy"), fs::Permissions::from_mode(0o400)).unwrap();
    let w = f.open();
    let r = w.review_unix_metadata_checkpoint().unwrap();
    let h = capture_workspace_metadata(&w, &f.cas, f.options(), &r, true).unwrap();
    assert_eq!(inspect(&f.cas, f.scope(), &h).unwrap().version, 4);
    assert_eq!(audit(&f.cas, f.scope(), &h).unwrap().unix_mode_entries, 5);
    let restore_review = review(&f.cas, f.scope(), &h, &f.target).unwrap();
    restore(&f.cas, f.scope(), &h, &restore_review, true).unwrap();
    assert_eq!(fs::metadata(f.target.join("copy")).unwrap().permissions().mode() & 0o7777, 0o400);
    assert_eq!(audit_materialized(&f.cas, f.scope(), &h, &f.target).unwrap().unix_mode_entries, 5);
}
