#![allow(clippy::unwrap_used,clippy::expect_used)]
use ai_model_store::{Store,Limits,storage::{References,Blocker}};
use std::fs;
fn setup()->(tempfile::TempDir,Store,std::path::PathBuf){
    let d=tempfile::tempdir().unwrap();
    #[cfg(unix)]{use std::os::unix::fs::PermissionsExt;fs::set_permissions(d.path(),fs::Permissions::from_mode(0o700)).unwrap();}
    let p=d.path().join("fixture");let mut v=b"GGUF".to_vec();v.extend(3u32.to_le_bytes());v.extend(1u64.to_le_bytes());v.extend(0u64.to_le_bytes());v.push(0);
    fs::write(&p,v).unwrap();let s=Store::open(d.path()).unwrap();(d,s,p)
}
fn limits()->Limits{Limits{max_import_bytes:4096,max_committed_blob_bytes:4096,metadata_bytes:4096}}
fn refs()->References{References{owner:[1;32],revision:1,complete:true,manifest_pins:vec![],blob_pins:vec![]}}
#[test]
fn shared_blob_counted_once_and_retained_until_all_references_removed(){
    let(_d,s,p)=setup();let a=s.import(&p,Some("a"),None,limits(),|_|true).unwrap();let b=s.import(&p,Some("b"),None,limits(),|_|true).unwrap();
    let i=s.storage_inventory(100,||false).unwrap();assert_eq!(i.blobs().count(),1);assert_eq!(i.manifests().count(),2);assert_eq!(i.usage().committed,a.manifest.bytes);
    let plan=i.preview_reclaim(&refs(),[1;32],&[a.manifest_sha256.clone()],&[]).unwrap();assert_eq!(plan.possible_blob_bytes,0);assert!(plan.blobs[0].blockers.contains(&Blocker::RetainedManifest));
    let plan=i.preview_reclaim(&refs(),[1;32],&[a.manifest_sha256,b.manifest_sha256],&[]).unwrap();assert_eq!(plan.possible_blob_bytes,a.manifest.bytes);
    assert_eq!(s.storage_inventory(100,||false).unwrap().manifests().count(),2);
}
#[test]
fn tags_pins_and_incomplete_coverage_block_reclamation(){
    let(_d,s,p)=setup();let a=s.import(&p,None,None,limits(),|_|true).unwrap();s.tag("favorite",&a.manifest_sha256).unwrap();
    let i=s.storage_inventory(100,||false).unwrap();let mut r=refs();r.complete=false;r.blob_pins.push(a.manifest.blob_sha256);
    let plan=i.preview_reclaim(&r,[1;32],&[a.manifest_sha256],&[]).unwrap();
    assert!(plan.manifests[0].blockers.contains(&Blocker::Tag("favorite".into())));assert!(plan.manifests[0].blockers.contains(&Blocker::IncompleteReferences));
    assert!(plan.blobs[0].blockers.contains(&Blocker::BlobPin));assert_eq!(plan.possible_blob_bytes,0);
}
#[test]
fn full_audit_rejects_tamper_and_inventory_is_bounded(){
    let(d,s,p)=setup();let a=s.import(&p,None,None,limits(),|_|true).unwrap();
    assert!(s.storage_inventory(1,||false).is_err());assert!(s.storage_inventory(100,||true).is_err());
    let i=s.storage_inventory(100,||false).unwrap();assert_eq!(s.audit_blobs(&i,100,|_,_|true).unwrap(),a.manifest.bytes);
    let path=d.path().join("blobs").join(a.manifest.blob_sha256);let mut bytes=fs::read(&path).unwrap();bytes[0]=0;fs::write(path,bytes).unwrap();
    assert!(s.audit_blobs(&i,100,|_,_|true).is_err());
}

#[test]
fn installed_inventory_includes_untagged_imports_and_separates_alias_history(){
    use ai_model_store::versioned_tags::{Identity,Change};
    let(_d,mut s,p)=setup();let a=s.import(&p,Some("a"),None,limits(),|_|true).unwrap();
    let b=s.import(&p,Some("b"),None,limits(),|_|true).unwrap();
    let c=s.import(&p,Some("untagged"),None,limits(),|_|true).unwrap();
    let identity=Identity{owner:[1;32],library:[2;32]};
    let review=s.preview_tag_change(identity,"named",[0;32],Change::Create(a.manifest_sha256.clone()),1,true).unwrap();
    let h=review.fingerprint();let snapshot=s.apply_tag_change(identity,review,h,1,true,||Some(1),|_|true).unwrap();
    let review=s.preview_tag_change(identity,"named",snapshot.fingerprint,Change::Update(b.manifest_sha256.clone()),2,true).unwrap();
    let h=review.fingerprint();s.apply_tag_change(identity,review,h,2,true,||Some(2),|_|true).unwrap();
    s.tag("legacy",&a.manifest_sha256).unwrap();
    let i=s.installed_models(identity,100,true,||false).unwrap();
    assert_eq!(i.rows().len(),3);assert_eq!(i.unique_model_bytes(),a.manifest.bytes);
    let row=i.rows().iter().find(|m|m.manifest==a.manifest_sha256).unwrap();
    assert_eq!(row.historical_aliases,vec!["named@1"]);assert_eq!(row.legacy_aliases,vec!["legacy"]);
    assert_eq!(row.shared_manifests,3);
    let row=i.rows().iter().find(|m|m.manifest==b.manifest_sha256).unwrap();assert_eq!(row.active_aliases,vec!["named"]);
    let row=i.rows().iter().find(|m|m.manifest==c.manifest_sha256).unwrap();assert!(row.active_aliases.is_empty());
    assert!(s.installed_models(Identity{owner:[9;32],..identity},100,true,||false).is_err());
}
#[test]
fn installed_verification_rejects_stale_inventory_and_same_length_tamper(){
    use ai_model_store::versioned_tags::Identity;
    let(d,s,p)=setup();let a=s.import(&p,None,None,limits(),|_|true).unwrap();
    let identity=Identity{owner:[1;32],library:[2;32]};
    let i=s.installed_models(identity,100,true,||false).unwrap();
    let receipt=s.verify_installed(identity,&i,&a.manifest_sha256,true,|_|true).unwrap();
    assert_eq!(receipt.bytes,a.manifest.bytes);
    assert!(s.verify_installed(identity,&i,&a.manifest_sha256,true,|_|false).is_err());
    s.tag("new",&a.manifest_sha256).unwrap();
    assert!(s.verify_installed(identity,&i,&a.manifest_sha256,true,|_|true).is_err());
    let i=s.installed_models(identity,100,true,||false).unwrap();
    let path=d.path().join("blobs").join(&a.manifest.blob_sha256);
    let mut bytes=fs::read(&path).unwrap();bytes[0]^=1;fs::write(path,bytes).unwrap();
    assert!(s.installed_models(identity,100,true,||false).is_ok());
    assert!(s.verify_installed(identity,&i,&a.manifest_sha256,true,|_|true).is_err());
}
