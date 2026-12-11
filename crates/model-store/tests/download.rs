#![allow(clippy::unwrap_used,clippy::expect_used)]
use ai_model_store::{Store,Limits,download::{Session,Budget,Spec,Error},marketplace as m};
use sha2::{Sha256,Digest};
use std::{fs,path::Path};
fn fixture()->Vec<u8>{
    fn text(out:&mut Vec<u8>,s:&str){out.extend_from_slice(&(s.len() as u64).to_le_bytes());out.extend_from_slice(s.as_bytes());}
    let mut v=b"GGUF".to_vec();v.extend(3u32.to_le_bytes());v.extend(1u64.to_le_bytes());v.extend(1u64.to_le_bytes());
    text(&mut v,"general.architecture");v.extend(8u32.to_le_bytes());text(&mut v,"llama");v.extend([0;256]);v
}
fn dir()->tempfile::TempDir{
    let d=tempfile::tempdir().unwrap();
    #[cfg(unix)]{use std::os::unix::fs::PermissionsExt;fs::set_permissions(d.path(),fs::Permissions::from_mode(0o700)).unwrap();}d
}
fn spec(bytes:&[u8])->Spec{
    let e=m::Entry{key:m::Key{model:"fixture".into(),version:"1".into(),variant:"q4".into()},publisher:"Fixture".into(),license:"Apache-2.0".into(),
        architecture:"llama".into(),quantization:"q4".into(),file_type:None,parameters:None,bytes:bytes.len() as u64,context:None,
        vision:m::Capability::Unknown,tools:m::Capability::Unknown,blob_sha256:format!("{:x}",Sha256::digest(bytes)),source_revision:"rev1".into(),homepage:None};
    let raw=m::encode(vec![e.clone()]).unwrap();let mut c=m::Catalog::new([1;32],[2;32]).unwrap();
    let rev=c.load([1;32],0,&raw,Sha256::digest(&raw).into(),1,1000).unwrap();
    let p=c.page([1;32],rev,&Default::default(),None,1,2).unwrap();
    c.download_spec([1;32],rev,&e.key,p.cards[0].digest,"https://example.com/model.gguf",[3;32],3,true).unwrap()
}
fn budget()->Budget{Budget{reserved_bytes:8192,jobs:2,chunk_bytes:64}}
fn limits()->Limits{Limits{max_import_bytes:8192,max_committed_blob_bytes:8192,metadata_bytes:4096}}
fn append(s:&mut Session<'_>,bytes:&[u8]){
    let r=s.next().unwrap();let cr=format!("bytes {}-{}/{}",r.start(),r.end(),bytes.len());let data=&bytes[r.start() as usize..=r.end() as usize];
    s.append(r,206,&cr,"\"v1\"",data,true,true).unwrap();
}
fn path(d:&Path,id:&str)->std::path::PathBuf{d.join("downloads").join(id).join("part")}
#[test]
fn resume_verify_and_install_then_discard_partial(){
    let d=dir();let bytes=fixture();let mut store=Store::open(d.path()).unwrap();
    let mut s=Session::open(&mut store,spec(&bytes),budget(),true,|_|true).unwrap();append(&mut s,&bytes);
    assert_eq!(s.progress().received,64);drop(s);drop(store);
    let mut store=Store::open(d.path()).unwrap();let mut s=Session::open(&mut store,spec(&bytes),budget(),true,|_|true).unwrap();
    assert_eq!(s.progress().received,64);
    while s.progress().received<s.progress().total{append(&mut s,&bytes);}
    let m=s.install(limits(),true,|_|true).unwrap();let p=s.progress();s.discard(p,true).unwrap();
    assert_eq!(store.verify(&m.manifest_sha256).unwrap().bytes,bytes.len() as u64);
}
#[test]
fn rejects_changed_etag_wrong_range_and_replay(){
    let d=dir();let bytes=fixture();let mut store=Store::open(d.path()).unwrap();
    let mut s=Session::open(&mut store,spec(&bytes),budget(),true,|_|true).unwrap();
    let stale=s.next().unwrap();append(&mut s,&bytes);assert!(s.validate_range(&stale).is_err());
    let r=s.next().unwrap();let cr=format!("bytes {}-{}/{}",r.start(),r.end(),bytes.len());
    assert!(matches!(s.append(r,206,&cr,"\"v2\"",&bytes[64..128],true,true),Err(Error::Integrity)));
    let r=s.next().unwrap();assert!(s.append(r,200,&cr,"\"v1\"",&bytes[64..128],true,true).is_err());
    assert_eq!(s.progress().received,64);
}
#[test]
fn resume_truncates_only_uncommitted_tail_and_detects_corruption(){
    use std::io::Write;
    let d=dir();let bytes=fixture();let sp=spec(&bytes);let id=sp.id().to_owned();let mut store=Store::open(d.path()).unwrap();
    let mut s=Session::open(&mut store,sp,budget(),true,|_|true).unwrap();append(&mut s,&bytes);drop(s);
    fs::OpenOptions::new().append(true).open(path(d.path(),&id)).unwrap().write_all(b"tail").unwrap();
    let s=Session::open(&mut store,spec(&bytes),budget(),true,|_|true).unwrap();assert_eq!(s.progress().received,64);drop(s);
    assert_eq!(fs::metadata(path(d.path(),&id)).unwrap().len(),64);fs::write(path(d.path(),&id),vec![0;64]).unwrap();
    assert!(matches!(Session::open(&mut store,spec(&bytes),budget(),true,|_|true),Err(Error::Integrity)));
}
#[test]
fn full_hash_mismatch_never_publishes_and_quota_is_checked(){
    let d=dir();let bytes=fixture();let mut store=Store::open(d.path()).unwrap();
    let mut b=budget();b.reserved_bytes=10;
    assert!(matches!(Session::open(&mut store,spec(&bytes),b,true,|_|true),Err(Error::Capacity)));
    let mut s=Session::open(&mut store,spec(&bytes),budget(),true,|_|true).unwrap();
    let mut bad=bytes.clone();let last=bad.len()-1;bad[last]=1;
    while s.progress().received<s.progress().total{append(&mut s,&bad);}
    assert!(matches!(s.install(limits(),true,|_|true),Err(Error::Integrity)));drop(s);
    assert_eq!(store.committed_bytes().unwrap(),0);
}

#[test]
fn quota_refuses_checkpoint_before_download_and_revalidates_resume(){
    use ai_model_store::{volume_quota::Policy,Error as StoreError};
    let d=dir();let bytes=fixture();let mut store=Store::open(d.path()).unwrap();
    let p=Policy{max_store_bytes:1,min_free_bytes:1,inventory_limit:100};
    assert!(matches!(Session::open_with_quota(&mut store,spec(&bytes),budget(),p,true,|_|true),Err(Error::Store(StoreError::Quota))));
    assert!(!d.path().join("downloads").exists());
    let mut s=Session::open(&mut store,spec(&bytes),budget(),true,|_|true).unwrap();
    append(&mut s,&bytes);drop(s);
    assert!(matches!(Session::open_with_quota(&mut store,spec(&bytes),budget(),p,true,|_|true),Err(Error::Store(StoreError::Quota))));
    let s=Session::open(&mut store,spec(&bytes),budget(),true,|_|true).unwrap();
    assert_eq!(s.progress().received,64);
}
#[test]
fn quota_denies_append_when_other_committed_bytes_consume_budget(){
    use ai_model_store::{volume_quota::Policy,Error as StoreError};
    let d=dir();let bytes=fixture();let mut store=Store::open(d.path()).unwrap();
    let p=Policy{max_store_bytes:1024*1024,min_free_bytes:1,inventory_limit:100};
    let mut s=Session::open_with_quota(&mut store,spec(&bytes),budget(),p,true,|_|true).unwrap();
    // Simulates unexpected staging pressure by another cooperating subsystem.
    // The host normally excludes concurrent writers with Store's lock.
    fs::write(d.path().join("staging").join("pressure"),vec![0;1024*1024]).unwrap();
    let r=s.next().unwrap();let cr=format!("bytes {}-{}/{}",r.start(),r.end(),bytes.len());
    assert!(matches!(s.append(r,206,&cr,"\"v1\"",&bytes[..64],true,true),Err(Error::Store(StoreError::Quota))));
    assert_eq!(s.progress().received,0);
}

#[test]
fn reviewed_restart_clears_only_this_partial_and_invalidates_old_ranges(){
    let d=dir();let bytes=fixture();let sp=spec(&bytes);let id=sp.id().to_owned();
    let mut store=Store::open(d.path()).unwrap();
    let mut s=Session::open(&mut store,sp,budget(),true,|_|true).unwrap();
    let original=s.next().unwrap();append(&mut s,&bytes);
    let review=s.preview_restart(10,[1;32],true).unwrap();assert_eq!(review.discarded_bytes(),64);
    let h=review.fingerprint();let stale=s.preview_restart(10,[2;32],true).unwrap();
    assert_eq!(s.restart(review,h,11,true).unwrap().received,0);
    assert!(s.validate_range(&original).is_err());assert!(s.restart(stale,[0;32],11,true).is_err());
    assert_eq!(fs::metadata(path(d.path(),&id)).unwrap().len(),0);
    let r=s.next().unwrap();let cr=format!("bytes {}-{}/{}",r.start(),r.end(),bytes.len());
    s.append(r,206,&cr,"\"v2\"",&bytes[..64],true,true).unwrap();
    drop(s);drop(store);let mut store=Store::open(d.path()).unwrap();
    let s=Session::open(&mut store,spec(&bytes),budget(),true,|_|true).unwrap();assert_eq!(s.progress().received,64);
}
#[test]
fn restart_requires_confirmation_and_fresh_checkpoint(){
    let d=dir();let bytes=fixture();let mut store=Store::open(d.path()).unwrap();
    let mut s=Session::open(&mut store,spec(&bytes),budget(),true,|_|true).unwrap();append(&mut s,&bytes);
    let a=s.preview_restart(1,[1;32],true).unwrap();assert!(s.restart(a,[0;32],2,true).is_err());
    let a=s.preview_restart(1,[1;32],true).unwrap();let h=a.fingerprint();
    assert!(s.restart(a,h,300001,true).is_err());
    let a=s.preview_restart(2,[2;32],true).unwrap();let h=a.fingerprint();
    append(&mut s,&bytes);assert!(s.restart(a,h,3,true).is_err());
    assert_eq!(s.progress().received,128);
}

#[test]
fn restart_generation_persists_and_inventory_reports_crash_tail(){
    use ai_model_store::download::PartialState;
    use std::io::Write;
    let d=dir();let bytes=fixture();let sp=spec(&bytes);let id=sp.id().to_owned();
    let mut store=Store::open(d.path()).unwrap();
    let mut s=Session::open(&mut store,sp,budget(),true,|_|true).unwrap();
    let original=s.next().unwrap();append(&mut s,&bytes);
    let review=s.preview_restart(10,[1;32],true).unwrap();let h=review.fingerprint();
    s.restart(review,h,11,true).unwrap();assert_eq!(s.checkpoint_generation(),1);
    drop(s);drop(store);
    fs::OpenOptions::new().append(true).open(path(d.path(),&id)).unwrap().write_all(b"tail").unwrap();
    let mut store=Store::open(d.path()).unwrap();
    let jobs=store.pending_downloads([1;32],10,true,||false).unwrap();
    assert_eq!(jobs.jobs[0].state,PartialState::CrashTail);assert_eq!(jobs.jobs[0].on_disk_bytes,4);
    assert_eq!(jobs.jobs[0].generation,1);assert_eq!(jobs.on_disk_bytes,4);
    assert_eq!(jobs.reserved_bytes,bytes.len() as u64);
    assert!(store.pending_downloads([9;32],10,true,||false).is_err());
    let s=Session::open(&mut store,spec(&bytes),budget(),true,|_|true).unwrap();
    assert_eq!(s.checkpoint_generation(),1);assert!(s.validate_range(&original).is_err());
    drop(s);
    let fresh=store.pending_downloads([1;32],10,true,||false).unwrap();
    assert_eq!(fresh.jobs[0].state,PartialState::Empty);assert_eq!(fresh.on_disk_bytes,0);
    assert_ne!(fresh.fingerprint,jobs.fingerprint);
}
#[test]
fn inventory_is_bounded_and_never_treats_complete_partial_as_installed(){
    use ai_model_store::download::PartialState;
    let d=dir();let bytes=fixture();let sp=spec(&bytes);let id=sp.id().to_owned();
    let mut store=Store::open(d.path()).unwrap();
    assert!(store.pending_downloads([1;32],0,true,||false).is_err());
    assert!(store.pending_downloads([1;32],10,false,||false).is_err());
    let mut s=Session::open(&mut store,sp,budget(),true,|_|true).unwrap();
    while s.progress().received<s.progress().total{append(&mut s,&bytes);}
    drop(s);
    let jobs=store.pending_downloads([1;32],10,true,||false).unwrap();
    assert_eq!(jobs.jobs[0].state,PartialState::CompleteUnverified);
    assert_eq!(store.committed_bytes().unwrap(),0);
    assert!(store.pending_downloads([1;32],10,true,||true).is_err());
    fs::write(d.path().join("downloads").join(id).join("unexpected"),b"x").unwrap();
    assert!(store.pending_downloads([1;32],10,true,||false).is_err());
    assert!(Session::open(&mut store,spec(&bytes),budget(),true,|_|true).is_err());
}
#[test]
fn older_checkpoint_without_generation_remains_readable(){
    let d=dir();let bytes=fixture();let sp=spec(&bytes);let id=sp.id().to_owned();
    let mut store=Store::open(d.path()).unwrap();
    let mut s=Session::open(&mut store,sp,budget(),true,|_|true).unwrap();append(&mut s,&bytes);drop(s);
    let checkpoint=d.path().join("downloads").join(id).join("checkpoint");
    let mut v:serde_json::Value=serde_json::from_slice(&fs::read(&checkpoint).unwrap()).unwrap();
    v.as_object_mut().unwrap().remove("generation");
    fs::write(checkpoint,serde_json::to_vec(&v).unwrap()).unwrap();
    let s=Session::open(&mut store,spec(&bytes),budget(),true,|_|true).unwrap();
    assert_eq!(s.checkpoint_generation(),0);assert_eq!(s.progress().received,64);
}

#[test]
fn pause_survives_reopen_and_resume_fences_old_ranges(){
    let d=dir();let bytes=fixture();let mut store=Store::open(d.path()).unwrap();
    let mut s=Session::open(&mut store,spec(&bytes),budget(),true,|_|true).unwrap();
    append(&mut s,&bytes);
    let p=s.progress();let old=s.next().unwrap();let g=s.checkpoint_generation();
    s.set_paused(p,g,true,true).unwrap();
    assert!(s.is_paused());assert!(s.next().is_err());assert!(s.validate_range(&old).is_err());
    drop(s);
    let inventory=store.pending_downloads([1;32],2,true,||false).unwrap();
    assert!(inventory.jobs[0].paused);assert_eq!(inventory.jobs[0].progress,p);
    drop(store);
    let mut store=Store::open(d.path()).unwrap();
    let mut s=Session::open(&mut store,spec(&bytes),budget(),true,|_|true).unwrap();
    assert!(s.is_paused());assert_eq!(s.progress(),p);
    assert!(s.set_paused(p,g,false,true).is_err());
    s.set_paused(p,s.checkpoint_generation(),false,true).unwrap();
    assert!(!s.is_paused());assert!(s.validate_range(&old).is_err());
    append(&mut s,&bytes);assert_eq!(s.progress().received,128);
}
#[test]
fn pause_requires_confirmation_and_exact_generation(){
    let d=dir();let bytes=fixture();let mut store=Store::open(d.path()).unwrap();
    let mut s=Session::open(&mut store,spec(&bytes),budget(),true,|_|true).unwrap();
    let p=s.progress();let g=s.checkpoint_generation();
    assert!(s.set_paused(p,g,true,false).is_err());
    assert!(s.set_paused(p,g+1,true,true).is_err());
    assert!(!s.is_paused());
    s.set_paused(p,g,true,true).unwrap();
    assert!(s.set_paused(p,g+1,true,true).is_err());
    assert!(s.set_paused(p,g,false,true).is_err());
    assert!(s.is_paused());assert_eq!(s.progress(),p);
}

#[test]
fn offline_recovery_rehashes_prefix_and_fences_old_review(){
    let d=dir();let bytes=fixture();let sp=spec(&bytes);let id=sp.id().to_owned();
    let mut store=Store::open(d.path()).unwrap();
    let mut s=Session::open(&mut store,sp,budget(),true,|_|true).unwrap();append(&mut s,&bytes);
    let p=s.progress();let old=s.next().unwrap();drop(s);
    use std::io::Write;
    fs::OpenOptions::new().append(true).open(path(d.path(),&id)).unwrap().write_all(b"tail").unwrap();
    assert!(store.preview_partial_recovery([9;32],&id,2,10,[1;32],true,||false).is_err());
    let a=store.preview_partial_recovery([1;32],&id,2,10,[1;32],true,||false).unwrap();
    let stale=store.preview_partial_recovery([1;32],&id,2,10,[2;32],true,||false).unwrap();
    assert_eq!(a.discarded_tail_bytes(),4);let h=a.fingerprint();
    assert_eq!(a.apply(&mut store,h,11,true,||false).unwrap(),p);
    let h=stale.fingerprint();assert!(stale.apply(&mut store,h,11,true,||false).is_err());
    let s=Session::open(&mut store,spec(&bytes),budget(),true,|_|true).unwrap();
    assert_eq!(s.progress(),p);assert_eq!(s.checkpoint_generation(),1);assert!(s.validate_range(&old).is_err());
}
#[test]
fn recovery_does_not_trim_corrupt_prefix_or_cancelled_job(){
    let d=dir();let bytes=fixture();let sp=spec(&bytes);let id=sp.id().to_owned();
    let mut store=Store::open(d.path()).unwrap();
    let mut s=Session::open(&mut store,sp,budget(),true,|_|true).unwrap();append(&mut s,&bytes);drop(s);
    let part=path(d.path(),&id);let mut data=fs::read(&part).unwrap();data[0]^=1;data.extend(b"tail");fs::write(&part,&data).unwrap();
    let a=store.preview_partial_recovery([1;32],&id,2,10,[1;32],true,||false).unwrap();
    let h=a.fingerprint();assert!(a.apply(&mut store,h,11,true,||false).is_err());
    assert_eq!(fs::read(&part).unwrap(),data);
    let a=store.preview_partial_recovery([1;32],&id,2,10,[2;32],true,||false).unwrap();
    let h=a.fingerprint();assert!(a.apply(&mut store,h,11,true,||true).is_err());
    assert_eq!(fs::read(&part).unwrap(),data);
}
#[test]
fn recovery_missing_empty_part_requires_current_confirmation(){
    let d=dir();let bytes=fixture();let sp=spec(&bytes);let id=sp.id().to_owned();
    let mut store=Store::open(d.path()).unwrap();
    let s=Session::open(&mut store,sp,budget(),true,|_|true).unwrap();drop(s);
    let part=path(d.path(),&id);fs::remove_file(&part).unwrap();
    let a=store.preview_partial_recovery([1;32],&id,2,10,[1;32],true,||false).unwrap();
    let h=a.fingerprint();assert!(a.apply(&mut store,h,60010,true,||false).is_err());assert!(!part.exists());
    let a=store.preview_partial_recovery([1;32],&id,2,11,[2;32],true,||false).unwrap();
    let h=a.fingerprint();assert_eq!(a.apply(&mut store,h,12,true,||false).unwrap().received,0);
    assert_eq!(fs::metadata(&part).unwrap().len(),0);
}

#[test]
fn reviewed_install_fences_duplicate_review_and_preserves_partial(){
    use ai_model_store::volume_quota::Policy;
    let d=dir();let bytes=fixture();let mut store=Store::open(d.path()).unwrap();
    let quota=Policy{max_store_bytes:2*1024*1024,min_free_bytes:1,inventory_limit:100};
    let mut s=Session::open_with_quota(&mut store,spec(&bytes),budget(),quota,true,|_|true).unwrap();
    while s.progress().received<s.progress().total{append(&mut s,&bytes);}
    let a=s.preview_install(limits(),10,[1;32],true).unwrap();
    let stale=s.preview_install(limits(),10,[2;32],true).unwrap();
    let expected=a.manifest_id().to_owned();let h=a.fingerprint();
    let installed=s.apply_install(a,h,11,true,||Some(11),|_|true).unwrap();
    assert_eq!(installed.manifest_sha256,expected);assert_eq!(s.checkpoint_generation(),1);
    let h=stale.fingerprint();assert!(s.apply_install(stale,h,12,true,||Some(12),|_|true).is_err());
    let a=s.preview_install(limits(),12,[3;32],true).unwrap();let h=a.fingerprint();
    let again=s.apply_install(a,h,13,true,||Some(13),|_|true).unwrap();
    assert!(again.reused_blob);assert_eq!(again.manifest_sha256,expected);
    drop(s);assert_eq!(store.verify(&expected).unwrap().bytes,bytes.len() as u64);
    assert_eq!(store.pending_downloads([1;32],2,true,||false).unwrap().jobs.len(),1);
}
#[test]
fn reviewed_install_rejects_missing_quota_wrong_confirmation_and_expiry(){
    use ai_model_store::volume_quota::Policy;
    let d=dir();let bytes=fixture();let mut store=Store::open(d.path()).unwrap();
    let mut s=Session::open(&mut store,spec(&bytes),budget(),true,|_|true).unwrap();
    while s.progress().received<s.progress().total{append(&mut s,&bytes);}
    assert!(s.preview_install(limits(),10,[1;32],true).is_err());drop(s);
    let quota=Policy{max_store_bytes:2*1024*1024,min_free_bytes:1,inventory_limit:100};
    let mut s=Session::open_with_quota(&mut store,spec(&bytes),budget(),quota,true,|_|true).unwrap();
    let a=s.preview_install(limits(),10,[1;32],true).unwrap();
    assert!(s.apply_install(a,[0;32],11,true,||Some(11),|_|true).is_err());
    let a=s.preview_install(limits(),10,[2;32],true).unwrap();let h=a.fingerprint();
    assert!(s.apply_install(a,h,60010,true,||Some(60010),|_|true).is_err());
    assert_eq!(s.checkpoint_generation(),0);drop(s);assert_eq!(store.committed_bytes().unwrap(),0);
}
#[test]
fn reviewed_install_detects_tampered_payload_and_requires_fresh_review(){
    use ai_model_store::volume_quota::Policy;
    let d=dir();let bytes=fixture();let sp=spec(&bytes);let id=sp.id().to_owned();let mut store=Store::open(d.path()).unwrap();
    let quota=Policy{max_store_bytes:2*1024*1024,min_free_bytes:1,inventory_limit:100};
    let mut s=Session::open_with_quota(&mut store,sp,budget(),quota,true,|_|true).unwrap();
    while s.progress().received<s.progress().total{append(&mut s,&bytes);}
    let a=s.preview_install(limits(),10,[1;32],true).unwrap();let h=a.fingerprint();
    let mut changed=bytes.clone();let last=changed.len()-1;changed[last]^=1;fs::write(path(d.path(),&id),changed).unwrap();
    assert!(s.apply_install(a,h,11,true,||Some(11),|_|true).is_err());
    drop(s);assert_eq!(store.committed_bytes().unwrap(),0);
}
