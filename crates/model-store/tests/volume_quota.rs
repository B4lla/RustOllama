#![allow(clippy::unwrap_used,clippy::expect_used)]
use ai_model_store::{volume_quota::{self as q,Policy,Demand},storage::Usage,Store,Limits,Error};
use std::fs;
fn policy()->Policy{Policy{max_store_bytes:2*1024*1024,min_free_bytes:1024,inventory_limit:100}}
fn usage()->Usage{Usage{committed:1000,manifest_bytes:20,tag_bytes:10,staging_bytes:50,download_bytes:400,download_reserved:1000,available:1024*1024}}
#[test]
fn reservations_not_double_counted_and_second_copy_included(){
    let u=usage();let a=q::assess(policy(),u,30,Demand{additional_reservation:500,staging_copy:500}).unwrap();
    assert_eq!(a.logical_current,1510);assert_eq!(a.outstanding_reserved,600);
    assert_eq!(a.projected_peak,1510+600+500+500+256*1024);
    assert_eq!(a.required_free,600+500+500+256*1024+1024);assert!(a.admitted());
}
#[test]
fn limit_and_free_margin_independently_block(){
    let demand=Demand{additional_reservation:0,staging_copy:100};
    let mut p=policy();p.max_store_bytes=1;
    let a=q::assess(p,usage(),0,demand).unwrap();assert!(!a.within_store_limit&&a.within_free_limit);
    let mut u=usage();u.available=1;
    let a=q::assess(policy(),u,0,demand).unwrap();assert!(a.within_store_limit&&!a.within_free_limit);
}
#[test]
fn inconsistent_accounting_overflow_and_invalid_policy_fail_closed(){
    let mut u=usage();u.download_bytes=u.download_reserved+1;
    let demand=Demand{additional_reservation:0,staging_copy:1};
    assert!(matches!(q::assess(policy(),u,0,demand),Err(Error::Integrity)));
    assert!(q::assess(policy(),usage(),u64::MAX,demand).is_err());
    let mut p=policy();p.min_free_bytes=0;
    assert!(q::assess(p,usage(),0,demand).is_err());
}
#[test]
fn local_import_rejected_before_publication(){
    let d=tempfile::tempdir().unwrap();
    #[cfg(unix)]{use std::os::unix::fs::PermissionsExt;fs::set_permissions(d.path(),fs::Permissions::from_mode(0o700)).unwrap();}
    let file=d.path().join("fixture");let mut v=b"GGUF".to_vec();v.extend(3u32.to_le_bytes());v.extend(1u64.to_le_bytes());v.extend(0u64.to_le_bytes());v.push(0);
    fs::write(&file,v).unwrap();let mut store=Store::open(d.path()).unwrap();
    let mut p=policy();p.max_store_bytes=1;
    let l=Limits{max_import_bytes:4096,max_committed_blob_bytes:4096,metadata_bytes:4096};
    assert!(matches!(store.import_with_quota(&file,None,None,l,p,true,|_|true),Err(Error::Quota)));
    assert_eq!(store.committed_bytes().unwrap(),0);
    assert_eq!(fs::read_dir(d.path().join("staging")).unwrap().count(),0);
}
