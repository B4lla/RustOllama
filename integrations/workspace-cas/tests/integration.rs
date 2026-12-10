#![allow(clippy::unwrap_used,clippy::expect_used)]
use ai_model_store::shared::{SharedCas,Scope,Limits};
use ai_workspace::{Workspace,ProjectSessions};
use ai_workspace_cas::{capture_workspace,capture_session,review,restore,CaptureOptions,MAX_OBJECTS};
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
