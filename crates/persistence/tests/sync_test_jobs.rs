use ai_domain::{OwnerId,ProjectId,WorkspaceId};
use ai_persistence::*;
use std::error::Error;
type TestResult=std::result::Result<(),Box<dyn Error>>;
const UID:u32=42;
const H:[u8;32]=[7;32];
fn artifact(id:&str)->ScheduleArtifact {ScheduleArtifact{id:id.into(),hash:H}}
async fn fixture()->std::result::Result<(tempfile::TempDir,Instance,WorkspaceId,ProjectId),Box<dyn Error>> {
    let dir=tempfile::tempdir()?;
    #[cfg(unix)] {use std::{fs,os::unix::fs::PermissionsExt};fs::set_permissions(dir.path(),fs::Permissions::from_mode(0o700))?;}
    let mut db=Instance::initialize(dir.path()).await?;db.bind_local_owner(UID,&OwnerId::parse("alice")?).await?;
    let w=WorkspaceId::parse("w")?;let p=ProjectId::parse("p")?;
    db.create_workspace(UID,&w).await?;db.create_project(UID,&p,&w).await?;
    let ws=PreferenceScope::Workspace(w.clone());
    for (namespace,id) in [(CasNamespace::Revision,"manifest"),(CasNamespace::Revision,"delta"),(CasNamespace::Artifact,"patch")] {
        db.record_cas_reference(UID,&ws,&CasObject{namespace,id:id.into()},BlobMetadata{hash:H,bytes:10,committed_ms:100},100,false).await?;
    }
    db.record_cas_reference(UID,&PreferenceScope::Project(p.clone()),&CasObject{namespace:CasNamespace::Artifact,id:"profile".into()},BlobMetadata{hash:H,bytes:10,committed_ms:100},100,false).await?;
    db.append_workspace_revision(UID,&w,None,"r1",false,&artifact("manifest"),101).await?;
    Ok((dir,db,w,p))
}
#[tokio::test]
async fn roots_and_delta_same_epoch_and_retirement() -> TestResult {
    let (dir,mut db,w,p)=fixture().await?;
    let mut root=RootDraft{id:"root".into(),identity_hash:H,policy_hash:H,review_ref:"review".into(),retired:false};
    assert_eq!(db.append_project_root(UID,&p,0,&root,102).await?,1);
    root.identity_hash=[8;32];assert!(db.append_project_root(UID,&p,1,&root,103).await.is_err());
    root.identity_hash=H;root.retired=true;assert_eq!(db.append_project_root(UID,&p,1,&root,103).await?,2);
    root.retired=false;assert!(db.append_project_root(UID,&p,2,&root,104).await.is_err());
    let head=db.workspace_revision_head(UID,&w).await?.ok_or(StoreError::Integrity)?;
    let next=db.append_workspace_revision(UID,&w,Some(&head),"r2",false,&artifact("manifest"),105).await?;
    let mut delta=DeltaDraft{id:"d".into(),base:"r1".into(),target:"r2".into(),manifest:artifact("delta")};
    db.record_workspace_delta(UID,&w,&delta,106).await?;
    db.append_workspace_revision(UID,&w,Some(&next),"r3",true,&artifact("manifest"),107).await?;
    delta.id="cross".into();delta.target="r3".into();
    assert!(db.record_workspace_delta(UID,&w,&delta,108).await.is_err());
    db.close().await;let db=Instance::open(dir.path()).await?;
    assert!(db.list_project_roots(UID,&p,None,10).await?.records[0].retired);
    db.close().await;Ok(())
}
fn snapshot(w:&WorkspaceId,k:&NodeKey)->SnapshotDraft {SnapshotDraft{id:"snap".into(),workspace:w.clone(),revision:"r1".into(),node:k.clone(),work_ref:"attempt".into(),policy_hash:H,bytes:10,acquired_ms:105,expires_ms:150}}
fn transfer()->TransferDraft {TransferDraft{id:"receipt".into(),manifest_hash:H,bytes_received:10,status:TransferStatus::Verified,evidence_hash:H}}
#[tokio::test]
async fn snapshot_receipt_patch_review_and_release() -> TestResult {
    let (dir,mut db,w,_)=fixture().await?;
    let k=db.record_node_epoch(UID,"node",0,H,"review",102,300).await?;
    let s=snapshot(&w,&k);db.record_snapshot_lease(UID,&s).await?;
    let d=PatchDraft{id:"patch".into(),snapshot_id:s.id.clone(),base_revision:s.revision.clone(),patch:artifact("patch"),precondition_hash:H,postcondition_hash:H,evidence_hash:H};
    assert!(db.record_patch_bundle(UID,&w,&d,106).await.is_err());
    let mut t=transfer();t.bytes_received=9;assert!(db.record_transfer_receipt(UID,&s,&t,106).await.is_err());
    db.record_transfer_receipt(UID,&s,&transfer(),106).await?;
    db.record_patch_bundle(UID,&w,&d,107).await?;
    let review=PatchReviewDraft{id:"review".into(),actor_ref:"actor".into(),decision:PatchDecision::Accepted,review_hash:H};
    let mut changed=d.clone();changed.postcondition_hash=[9;32];assert!(db.record_patch_review(UID,&w,&changed,&review,108).await.is_err());
    db.record_patch_review(UID,&w,&d,&review,108).await?;
    assert!(db.record_snapshot_release(UID,&s,H,106).await.is_err());
    db.record_snapshot_release(UID,&s,H,160).await?;
    db.close().await;let db=Instance::open(dir.path()).await?;
    assert_eq!(db.list_patch_bundles(UID,&w,None,10).await?.records[0].state,PatchState::Accepted);
    assert_eq!(db.list_snapshot_leases(UID,&w,None,10).await?.records[0].released_ms,Some(160));
    db.close().await;Ok(())
}
fn profile()->TestProfileDraft {TestProfileDraft{id:"profile".into(),profile:artifact("profile"),policy_hash:H,review_ref:"review".into(),os:TestOs::Linux,arch:TestArch::X86_64,timeout_ms:100}}
fn job(w:&WorkspaceId,id:&str)->TestJobDraft {TestJobDraft{id:id.into(),profile_id:"profile".into(),profile_revision:1,workspace:w.clone(),revision_id:"r1".into(),idempotency_key:format!("key-{id}"),deadline_ms:170}}
#[tokio::test]
async fn test_profile_job_idempotency_scope_timeout_and_cancel() -> TestResult {
    let (dir,mut db,w,p)=fixture().await?;
    db.append_test_profile(UID,&p,0,&profile(),102).await?;
    assert_eq!(db.current_test_profile(UID,&p,"profile").await?.ok_or(StoreError::Integrity)?.os,TestOs::Linux);
    let mut j=job(&w,"a");j.deadline_ms=300;assert!(db.record_test_job(UID,&p,&j,103).await.is_err());
    j.deadline_ms=170;assert!(db.record_test_job(UID,&p,&j,103).await?);assert!(!db.record_test_job(UID,&p,&j,103).await?);
    assert!(db.record_test_job(UID,&p,&j,104).await.is_err());
    db.record_test_job(UID,&p,&job(&w,"b"),104).await?;
    db.cancel_test_draft(UID,&p,"a",105).await?;
    assert_eq!(db.recover_test_jobs(UID,&p,169,1).await?.expired,0);
    assert_eq!(db.recover_test_jobs(UID,&p,170,1).await?.expired,1);
    assert!(db.read_test_result(UID,&p,"b").await?.is_none());
    db.close().await;let db=Instance::open(dir.path()).await?;
    let page=db.list_test_jobs(UID,&p,None,1).await?;
    assert_eq!(page.records[0].state,TestJobState::Cancelled);
    assert_eq!(db.list_test_jobs(UID,&p,page.next.as_deref(),1).await?.records[0].state,TestJobState::Cancelled);
    db.close().await;Ok(())
}
#[tokio::test]
async fn recovery_keeps_both_leases_for_active_test() -> TestResult {
    use sqlx::sqlite::{SqliteConnectOptions,SqlitePoolOptions};
    let (dir,mut db,w,p)=fixture().await?;
    db.append_test_profile(UID,&p,0,&profile(),102).await?;db.record_test_job(UID,&p,&job(&w,"a"),103).await?;
    let k=db.record_node_epoch(UID,"node",0,H,"review",103,300).await?;
    db.append_node_inventory(UID,&k,0,&InventoryDraft{boot_id:"boot".into(),hash:H,domains:vec![MemoryDomain{id:"ram".into(),kind:MemoryDomainKind::System,installed:Some(100),available:Some(100),reservable:Some(100),observation:CapacityObservation::Measured}],devices:vec![]},104).await?;
    let l=ResourceReservation{id:"lease".into(),node:k.clone(),inventory:1,domain:"ram".into(),work_ref:"attempt".into(),kind:ResourceKind::Test,bytes:20,acquired_ms:105,expires_ms:150};
    db.record_resource_reservation(UID,&l).await?;
    let s=snapshot(&w,&k);db.record_snapshot_lease(UID,&s).await?;db.record_transfer_receipt(UID,&s,&transfer(),106).await?;
    db.close().await;
    // SQL fixture only. No test execution or public attempt writer.
    let pool=SqlitePoolOptions::new().max_connections(1).connect_with(SqliteConnectOptions::new().filename(dir.path().join("state.sqlite3")).foreign_keys(true)).await?;
    sqlx::query("INSERT INTO test_job_attempt VALUES('alice','a','attempt','lease','snap',?,'linux','x86_64',107)").bind(H.as_slice()).execute(&pool).await?;
    sqlx::query("INSERT INTO test_job_event VALUES('alice','a',1,'reserved',107,NULL)").execute(&pool).await?;
    sqlx::query("INSERT INTO test_job_event VALUES('alice','a',2,'running',108,NULL)").execute(&pool).await?;
    pool.close().await;let mut db=Instance::open(dir.path()).await?;
    assert!(db.recover_test_jobs(UID,&p,107,1).await.is_err());
    assert_eq!(db.recover_test_jobs(UID,&p,170,1).await?.unknown,1);
    assert_eq!(db.list_test_jobs(UID,&p,None,10).await?.records[0].state,TestJobState::Unknown);
    assert!(db.list_snapshot_leases(UID,&w,None,10).await?.records[0].released_ms.is_none());
    assert!(db.list_resource_reservations(UID,"node",None,10).await?.records[0].released_ms.is_none());
    assert!(db.cancel_test_draft(UID,&p,"a",171).await.is_err());
    db.close().await;Ok(())
}

