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
