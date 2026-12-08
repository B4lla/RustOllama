use ai_domain::{OwnerId,WorkspaceId};
use ai_persistence::*;
use sha2::{Digest,Sha256};
use std::{error::Error,fs};
type TestResult=std::result::Result<(),Box<dyn Error>>;
const UID:u32=42;
fn blob(data:&[u8])->VerifiedBlob{VerifiedBlob{hash:Sha256::digest(data).into(),bytes:data.len() as u64}}
fn object(id:&str)->CasObject{CasObject{namespace:CasNamespace::Artifact,id:id.into()}}
fn limits()->CasPhysicalLimits{CasPhysicalLimits{max_blob_bytes:1024,max_committed_bytes:1024,max_entries:32}}
fn audit()->CasAuditLimits{CasAuditLimits{max_entries:32,max_verify_bytes:1024}}
fn filename(h:[u8;32])->String{h.iter().map(|b|format!("{b:02x}")).collect::<Vec<_>>().concat()}
async fn fixture()->std::result::Result<(tempfile::TempDir,Instance),Box<dyn Error>>{
    let dir=tempfile::tempdir()?;
    #[cfg(unix)] {use std::os::unix::fs::PermissionsExt;fs::set_permissions(dir.path(),fs::Permissions::from_mode(0o700))?;}
    let mut db=Instance::initialize(dir.path()).await?;db.bind_local_owner(UID,&OwnerId::parse("alice")?).await?;
    db.create_workspace(UID,&WorkspaceId::parse("w")?).await?;Ok((dir,db))
}
#[tokio::test]
async fn physical_dedup_requires_full_input_and_scope_survives_reopen()->TestResult{
    let (dir,mut db)=fixture().await?;let g=PreferenceScope::Global;let w=PreferenceScope::Workspace(WorkspaceId::parse("w")?);
    let a=object("a");let data=b"hello";let expected=blob(data);
    assert_eq!(db.import_cas_bytes(UID,&g,&a,expected,100,false,limits(),&data[..],|_|true).await?,expected);
    assert!(db.read_cas_bytes(UID,&w,&a,expected.hash,10).await.is_err());
    assert!(db.read_cas_bytes(UID+1,&g,&a,expected.hash,10).await.is_err());
    assert!(db.import_cas_bytes(UID,&w,&a,expected,101,false,limits(),&b"wrong"[..],|_|true).await.is_err());
    db.import_cas_bytes(UID,&w,&a,expected,101,false,limits(),&data[..],|_|true).await?;
    db.import_cas_bytes(UID,&g,&a,expected,100,false,limits(),&data[..],|_|true).await?;
    assert_eq!(fs::read_dir(dir.path().join("cas-v1/blobs"))?.count(),1);
    assert!(db.audit_physical_cas(UID,audit()).await?.clean());
    db.close().await;let db=Instance::open(dir.path()).await?;
    assert_eq!(db.read_cas_bytes(UID,&w,&a,expected.hash,5).await?,data);
    assert!(matches!(db.read_cas_bytes(UID,&g,&a,expected.hash,4).await,Err(StoreError::CasLimit)));
    assert_eq!(db.verify_cas_blob(UID,&g,&a,expected.hash,5).await?,expected);
    db.close().await;Ok(())
}
#[tokio::test]
async fn cancellation_wrong_size_quota_and_tombstone_no_unlink()->TestResult{
    let (dir,mut db)=fixture().await?;let g=PreferenceScope::Global;let a=object("a");let data=b"hello";let expected=blob(data);
    assert!(matches!(db.import_cas_bytes(UID,&g,&a,expected,100,false,limits(),&data[..],|n|n==0).await,Err(StoreError::CasCancelled)));
    assert!(db.import_cas_bytes(UID,&g,&a,expected,100,false,limits(),&b"helloo"[..],|_|true).await.is_err());
    assert!(db.list_cas_references(UID,&g,CasNamespace::Artifact,None,10).await?.records.is_empty());
    assert!(db.audit_physical_cas(UID,audit()).await?.clean());
    let quota=CasPhysicalLimits{max_blob_bytes:10,max_committed_bytes:5,max_entries:1};
    db.import_cas_bytes(UID,&g,&a,expected,100,false,quota,&data[..],|_|true).await?;
    assert!(db.import_cas_bytes(UID,&g,&object("b"),blob(b"x"),101,false,quota,&b"x"[..],|_|true).await.is_err());
    db.tombstone_cas_reference(UID,&g,&a,expected.hash,102).await?;
    assert!(db.read_cas_bytes(UID,&g,&a,expected.hash,5).await.is_err());
    assert!(db.import_cas_bytes(UID,&g,&a,expected,103,false,limits(),&data[..],|_|true).await.is_err());
    assert!(dir.path().join("cas-v1/blobs").join(filename(expected.hash)).is_file());
    assert!(db.audit_physical_cas(UID,audit()).await?.clean());
    db.close().await;Ok(())
}
#[tokio::test]
async fn audit_distinguishes_missing_corrupt_orphan_and_budget()->TestResult{
    let (dir,mut db)=fixture().await?;let g=PreferenceScope::Global;let a=object("a");let expected=blob(b"hello");
    db.import_cas_bytes(UID,&g,&a,expected,100,false,limits(),&b"hello"[..],|_|true).await?;
    let missing=blob(b"missing");db.record_cas_reference(UID,&g,&object("m"),BlobMetadata{hash:missing.hash,bytes:missing.bytes,committed_ms:101},101,false).await?;
    let root=dir.path().join("cas-v1/blobs");
    fs::write(root.join(filename(expected.hash)),b"wrong")?;
    let orphan=blob(b"orphan");fs::write(root.join(filename(orphan.hash)),b"orphan")?;
    fs::write(dir.path().join("cas-v1/staging/stale"),b"stale")?;
    assert!(matches!(db.read_cas_bytes(UID,&g,&a,expected.hash,5).await,Err(StoreError::CasContentMismatch)));
    assert!(db.import_cas_bytes(UID,&g,&object("b"),expected,102,false,limits(),&b"hello"[..],|_|true).await.is_err());
    assert!(matches!(db.audit_physical_cas(UID,CasAuditLimits{max_entries:32,max_verify_bytes:4}).await,Err(StoreError::CasLimit)));
    let report=db.audit_physical_cas(UID,audit()).await?;
    assert_eq!((report.tracked,report.corrupt,report.missing,report.untracked,report.staging_entries),(2,1,1,1,1));
    assert!(!report.clean());
    // Adopt existing bytes only after full supplied input and verification.
    db.import_cas_bytes(UID,&g,&object("orphan"),orphan,103,false,limits(),&b"orphan"[..],|_|true).await?;
    assert_eq!(db.audit_physical_cas(UID,audit()).await?.untracked,0);
    db.close().await;Ok(())
}
#[tokio::test]
async fn empty_physical_layout_blocks_sqlite_fixture_backup()->TestResult{
    let dir=tempfile::tempdir()?;let out=tempfile::tempdir()?;
    #[cfg(unix)] {use std::os::unix::fs::PermissionsExt;for p in [dir.path(),out.path()]{fs::set_permissions(p,fs::Permissions::from_mode(0o700))?;}}
    let mut db=Instance::initialize(dir.path()).await?;db.bind_local_owner(UID,&OwnerId::parse("alice")?).await?;
    let _=db.import_cas_bytes(UID,&PreferenceScope::Global,&object("a"),blob(b"a"),100,false,limits(),&b"a"[..],|_|false).await;
    assert!(matches!(db.backup(&out.path().join("copy.sqlite3")).await,Err(StoreError::HistorySnapshotBlocked)));
    db.close().await;
    assert!(Instance::backup_preflight(dir.path()).await?.fixture_blocked);
    Ok(())
}
#[cfg(unix)]
#[tokio::test]
async fn physical_cas_rejects_symlink_blob()->TestResult{
    use std::os::unix::fs::symlink;
    let (dir,mut db)=fixture().await?;let g=PreferenceScope::Global;let a=object("a");let expected=blob(b"hello");
    db.import_cas_bytes(UID,&g,&a,expected,100,false,limits(),&b"hello"[..],|_|true).await?;
    let file=dir.path().join("cas-v1/blobs").join(filename(expected.hash));fs::remove_file(&file)?;
    let external=dir.path().join("external");fs::write(&external,b"hello")?;symlink(&external,&file)?;
    assert!(matches!(db.read_cas_bytes(UID,&g,&a,expected.hash,5).await,Err(StoreError::UnsafePath)));
    assert!(db.audit_physical_cas(UID,audit()).await.is_err());
    db.close().await;Ok(())
}
