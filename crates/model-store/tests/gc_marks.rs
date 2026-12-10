#![allow(clippy::unwrap_used,clippy::expect_used)]
use ai_model_store::{Store,Limits,gc_marks::{Coverage,Blocker,GRACE_MS},storage::References};
use std::fs;
fn setup()->(tempfile::TempDir,Store,String,u64){
    let d=tempfile::tempdir().unwrap();
    #[cfg(unix)]{use std::os::unix::fs::PermissionsExt;fs::set_permissions(d.path(),fs::Permissions::from_mode(0o700)).unwrap();}
    let p=d.path().join("fixture");let mut v=b"GGUF".to_vec();v.extend(3u32.to_le_bytes());v.extend(1u64.to_le_bytes());v.extend(0u64.to_le_bytes());v.push(0);
    fs::write(&p,v).unwrap();let s=Store::open(d.path()).unwrap();
    let a=s.import(&p,None,None,Limits{max_import_bytes:4096,max_committed_blob_bytes:4096,metadata_bytes:4096},|_|true).unwrap();
    // Simulate an already orphaned blob from a crashed importer.
    fs::remove_file(d.path().join("manifests").join(a.manifest_sha256)).unwrap();
    (d,s,a.manifest.blob_sha256,a.manifest.bytes)
}
fn coverage()->Coverage{Coverage{owner:[1;32],library:[2;32],epoch:[3;32],continuous:true}}
fn refs(revision:u64)->References{References{owner:[1;32],revision,complete:true,manifest_pins:vec![],blob_pins:vec![]}}
#[test]
fn grace_survives_reopen_but_never_deletes(){
    let(d,mut s,id,bytes)=setup();let c=coverage();let r=refs(1);
    let mark=s.observe_gc(&c,&r,0,10,100,true,||false).unwrap();
    assert_eq!(mark.marks[0].eligible_after_ms,10+GRACE_MS);
    drop(s);let s=Store::open(d.path()).unwrap();
    let restored=s.gc_marks(&c).unwrap().unwrap();assert_eq!(restored,mark);
    let before=s.preview_sweep(&c,&r,mark.fingerprint,&[id.clone()],9+GRACE_MS,100,||false).unwrap();
    assert_eq!(before.candidates()[0].blockers,vec![Blocker::Grace]);
    assert!(s.revalidate_sweep(&c,&r,&before,before.fingerprint(),10+GRACE_MS,100,true,||false).is_err());
    let ready=s.preview_sweep(&c,&r,mark.fingerprint,&[id.clone()],10+GRACE_MS,100,||false).unwrap();
    assert_eq!(ready.possible_bytes(),bytes);
    assert_eq!(s.revalidate_sweep(&c,&r,&ready,ready.fingerprint(),11+GRACE_MS,100,true,||false).unwrap(),bytes);
    assert!(d.path().join("blobs").join(id).exists());
}
#[test]
fn pin_and_coverage_loss_restart_grace(){
    let(_d,mut s,id,_)=setup();let mut c=coverage();
    let mark=s.observe_gc(&c,&refs(1),0,10,100,true,||false).unwrap();
    let mut r=refs(2);r.blob_pins.push(id.clone());
    let pinned=s.observe_gc(&c,&r,mark.revision,20,100,true,||false).unwrap();assert!(pinned.marks.is_empty());
    let mark=s.observe_gc(&c,&refs(3),pinned.revision,30,100,true,||false).unwrap();
    assert_eq!(mark.marks[0].first_unreferenced_ms,30);
    c.epoch=[4;32];c.continuous=false;
    let lost=s.observe_gc(&c,&refs(4),mark.revision,40,100,true,||false).unwrap();assert!(lost.marks.is_empty());
    assert!(s.preview_sweep(&c,&refs(4),lost.fingerprint,&[id.clone()],50,100,||false).is_err());
    c.continuous=true;
    let fresh=s.observe_gc(&c,&refs(5),lost.revision,60,100,true,||false).unwrap();
    assert_eq!(fresh.marks[0].first_unreferenced_ms,60);
}
#[test]
fn stale_preview_and_references_never_revalidate(){
    let(_d,mut s,id,_)=setup();let c=coverage();let r=refs(1);
    let mark=s.observe_gc(&c,&r,0,10,100,true,||false).unwrap();
    let preview=s.preview_sweep(&c,&r,mark.fingerprint,&[id.clone()],10+GRACE_MS,100,||false).unwrap();
    let mut pinned=refs(2);pinned.blob_pins.push(id.clone());
    assert!(s.revalidate_sweep(&c,&pinned,&preview,preview.fingerprint(),11+GRACE_MS,100,true,||false).is_err());
    let changed=s.preview_sweep(&c,&pinned,mark.fingerprint,&[id],11+GRACE_MS,100,||false).unwrap();
    assert_eq!(changed.candidates()[0].blockers,vec![Blocker::Pin]);
    assert_eq!(changed.possible_bytes(),0);
    assert!(s.observe_gc(&c,&pinned,0,12+GRACE_MS,100,true,||false).is_err());
}
#[test]
fn referenced_blob_and_tampered_journal_fail_closed(){
    let(d,mut s,id,_)=setup();let c=coverage();let r=refs(1);
    let mark=s.observe_gc(&c,&r,0,10,100,true,||false).unwrap();
    s.import(&d.path().join("fixture"),Some("new"),None,Limits{max_import_bytes:4096,max_committed_blob_bytes:4096,metadata_bytes:4096},|_|true).unwrap();
    let preview=s.preview_sweep(&c,&refs(2),mark.fingerprint,&[id],10+GRACE_MS,100,||false).unwrap();
    assert!(preview.candidates()[0].blockers.contains(&Blocker::Referenced));assert_eq!(preview.possible_bytes(),0);
    fs::write(d.path().join("gc/marks.json"),b"{}").unwrap();
    assert!(s.gc_marks(&c).is_err());assert!(s.observe_gc(&c,&refs(2),mark.revision,11+GRACE_MS,100,true,||false).is_err());
}
#[test]
fn wrong_library_clock_and_cancel_leave_journal_unchanged(){
    let(_d,mut s,_,_)=setup();let c=coverage();let r=refs(1);
    let mark=s.observe_gc(&c,&r,0,10,100,true,||false).unwrap();
    let mut other=c;other.library=[9;32];assert!(s.gc_marks(&other).is_err());
    assert!(s.observe_gc(&c,&r,mark.revision,9,100,true,||false).is_err());
    assert!(s.observe_gc(&c,&r,mark.revision,11,100,true,||true).is_err());
    assert_eq!(s.gc_marks(&c).unwrap().unwrap(),mark);
}
