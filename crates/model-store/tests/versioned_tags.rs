#![allow(clippy::unwrap_used,clippy::expect_used)]
use ai_model_store::{Store,Limits,versioned_tags::{Identity,Change,Operation},storage::{References,Blocker}};
use std::fs;
fn setup()->(tempfile::TempDir,Store,String,String){
    let d=tempfile::tempdir().unwrap();
    #[cfg(unix)]{use std::os::unix::fs::PermissionsExt;fs::set_permissions(d.path(),fs::Permissions::from_mode(0o700)).unwrap();}
    let p=d.path().join("fixture");let mut v=b"GGUF".to_vec();v.extend(3u32.to_le_bytes());v.extend(1u64.to_le_bytes());v.extend(0u64.to_le_bytes());v.push(0);
    fs::write(&p,v).unwrap();let s=Store::open(d.path()).unwrap();
    let l=Limits{max_import_bytes:4096,max_committed_blob_bytes:4096,metadata_bytes:4096};
    let a=s.import(&p,Some("a"),None,l,|_|true).unwrap();
    let b=s.import(&p,Some("b"),None,l,|_|true).unwrap();
    (d,s,a.manifest_sha256,b.manifest_sha256)
}
fn identity()->Identity{Identity{owner:[1;32],library:[2;32]}}
fn apply(s:&mut Store,c:Change,now:u64){
    let i=identity();let prior=s.tag_history(i,"model",true).unwrap();
    let p=s.preview_tag_change(i,"model",prior.fingerprint,c,now,true).unwrap();let h=p.fingerprint();
    s.apply_tag_change(i,p,h,now,true,||Some(now),|_|true).unwrap();
}
#[test]
fn legacy_adopt_update_rollback_and_reopen(){
    let(d,mut s,a,b)=setup();s.tag("model",&a).unwrap();
    assert!(s.tag_history(identity(),"model",true).unwrap().legacy);
    apply(&mut s,Change::Adopt,1);apply(&mut s,Change::Update(b.clone()),2);
    assert_eq!(s.resolve_tag("model").unwrap(),b);
    apply(&mut s,Change::Rollback(1),3);
    drop(s);let s=Store::open(d.path()).unwrap();
    assert_eq!(s.resolve_tag("model").unwrap(),a);
    let h=s.tag_history(identity(),"model",true).unwrap();
    assert_eq!(h.revision,3);assert_eq!(h.versions[2].operation,Operation::Rollback);
}
#[test]
fn retired_tag_keeps_history_pinned_and_cannot_reuse(){
    let(_d,mut s,a,b)=setup();apply(&mut s,Change::Create(a.clone()),1);apply(&mut s,Change::Update(b.clone()),2);
    let before=s.storage_inventory(100,||false).unwrap().fingerprint();
    apply(&mut s,Change::Retire,3);assert!(s.resolve_tag("model").is_err());
    let i=s.storage_inventory(100,||false).unwrap();assert_ne!(i.fingerprint(),before);
    let refs=References{owner:[1;32],revision:1,complete:true,manifest_pins:vec![],blob_pins:vec![]};
    let p=i.preview_reclaim(&refs,[1;32],&[a.clone(),b],&[]).unwrap();
    assert_eq!(p.possible_blob_bytes,0);
    assert!(p.manifests.iter().all(|m|m.blockers.iter().any(|b|matches!(b,Blocker::Tag(_)))));
    let h=s.tag_history(identity(),"model",true).unwrap();
    assert!(s.preview_tag_change(identity(),"model",h.fingerprint,Change::Create(a),4,true).is_err());
}
#[test]
fn review_replay_wrong_identity_expiry_and_cancel(){
    let(_d,mut s,a,b)=setup();let i=identity();
    let p=s.preview_tag_change(i,"model",[0;32],Change::Create(a.clone()),1,true).unwrap();
    let h=p.fingerprint();let mut other=i;other.library=[9;32];
    assert!(s.apply_tag_change(other,p,h,1,true,||Some(1),|_|true).is_err());
    let p=s.preview_tag_change(i,"model",[0;32],Change::Create(a.clone()),1,true).unwrap();
    let h=p.fingerprint();assert!(s.apply_tag_change(i,p,h,1,true,||Some(300001),|_|true).is_err());
    let p=s.preview_tag_change(i,"model",[0;32],Change::Create(a.clone()),1,true).unwrap();
    let h=p.fingerprint();assert!(s.apply_tag_change(i,p,h,1,true,||Some(1),|_|false).is_err());
    let stale=s.preview_tag_change(i,"model",[0;32],Change::Create(b),1,true).unwrap();
    let h=stale.fingerprint();apply(&mut s,Change::Create(a.clone()),2);
    assert!(s.apply_tag_change(i,stale,h,2,true,||Some(2),|_|true).is_err());
    assert_eq!(s.resolve_tag("model").unwrap(),a);
}
#[test]
fn tampered_tag_fails_inventory_and_missing_rollback_is_rejected(){
    let(d,mut s,a,_)=setup();apply(&mut s,Change::Create(a),1);
    let h=s.tag_history(identity(),"model",true).unwrap();
    assert!(s.preview_tag_change(identity(),"model",h.fingerprint,Change::Rollback(99),2,true).is_err());
    fs::write(d.path().join("tags/tag-model"),b"{}").unwrap();
    assert!(s.storage_inventory(100,||false).is_err());
    assert!(s.tag_history(identity(),"model",true).is_err());
}

#[test]
fn named_models_list_retired_and_legacy_without_claiming_runtime(){
    let(_d,mut s,a,b)=setup();
    s.tag("legacy",&a).unwrap();
    apply(&mut s,Change::Create(a),1);apply(&mut s,Change::Update(b),2);apply(&mut s,Change::Retire,3);
    let rows=s.named_models(identity(),10,true,||false).unwrap();
    assert_eq!(rows.len(),2);assert_eq!(rows[0].tag,"legacy");assert!(rows[0].legacy);
    assert_eq!(rows[1].tag,"model");assert!(rows[1].current.is_none());assert_eq!(rows[1].versions.len(),3);
    assert!(s.named_models(identity(),1,true,||false).is_err());
    assert!(s.named_models(identity(),10,false,||false).is_err());
    assert!(s.named_models(identity(),10,true,||true).is_err());
    let mut other=identity();other.library=[9;32];assert!(s.named_models(other,10,true,||false).is_err());
}
