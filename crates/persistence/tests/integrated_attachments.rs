use ai_domain::{OwnerId,WorkspaceId};
use ai_persistence::*;
use sha2::{Digest,Sha256};
use std::{error::Error,fs};
type TestResult=std::result::Result<(),Box<dyn Error>>;
const UID:u32=42;
fn blob(data:&[u8])->VerifiedBlob{VerifiedBlob{hash:Sha256::digest(data).into(),bytes:data.len() as u64}}
fn artifact(id:&str,data:&[u8])->ScheduleArtifact{ScheduleArtifact{id:id.into(),hash:blob(data).hash}}
fn limits()->CasPhysicalLimits{CasPhysicalLimits{max_blob_bytes:65536,max_committed_bytes:262144,max_entries:32}}
async fn fixture()->std::result::Result<(tempfile::TempDir,Instance,WorkspaceId),Box<dyn Error>>{
    let dir=tempfile::tempdir()?;
    #[cfg(unix)] {use std::os::unix::fs::PermissionsExt;fs::set_permissions(dir.path(),fs::Permissions::from_mode(0o700))?;}
    let mut db=Instance::initialize(dir.path()).await?;db.bind_local_owner(UID,&OwnerId::parse("alice")?).await?;
    let w=WorkspaceId::parse("w")?;db.create_workspace(UID,&w).await?;Ok((dir,db,w))
}
async fn revision(db:&mut Instance,w:&WorkspaceId)->std::result::Result<WorkspaceSnapshot,Box<dyn Error>>{
    let data=b"workspace manifest";let b=blob(data);let scope=PreferenceScope::Workspace(w.clone());
    db.import_cas_bytes(UID,&scope,&CasObject{namespace:CasNamespace::Revision,id:"rev".into()},b,100,false,limits(),&data[..],|_|true).await?;
    db.append_workspace_revision(UID,w,None,"r1",false,&artifact("rev",data),101).await?;Ok(db.current_workspace_snapshot(UID,&scope).await?.ok_or(StoreError::Integrity)?)
}
fn attachment(data:&[u8],media:AttachmentMedia)->AttachmentDraft{AttachmentDraft{id:"a".into(),content:artifact("a-content",data),bytes:data.len() as u64,media}}
#[tokio::test]
async fn text_ranges_and_revocation()->TestResult{
    let (dir,mut db,w)=fixture().await?;let scope=PreferenceScope::Workspace(w.clone());let snapshot=revision(&mut db,&w).await?;
    let bad=[0xff,0xfe];assert!(db.import_attachment(UID,&scope,&attachment(&bad,AttachmentMedia::Text),102,limits(),&bad[..],|_|true).await.is_err());
    let data="uno\r\ndos ñ\nfin".as_bytes();let d=attachment(data,AttachmentMedia::Text);
    db.import_attachment(UID,&scope,&d,102,limits(),data,|_|true).await?;
    db.import_attachment(UID,&scope,&d,102,limits(),data,|_|true).await?;
    assert!(db.index_attachment_text(UID,&scope,"src","a",None,0,&snapshot,100,3,103).await.is_err());
    let head=db.index_attachment_text(UID,&scope,"src","a",None,0,&snapshot,100,8,103).await?;
    assert_eq!(db.read_indexed_text_chunk(UID,&scope,&head,1,100).await?,"uno\r\n");
    assert_eq!(db.read_indexed_text_chunk(UID,&scope,&head,2,100).await?,"dos ñ\n");
    let other=b"changed";db.import_cas_bytes(UID,&scope,&CasObject{namespace:CasNamespace::Revision,id:"rev2".into()},blob(other),104,false,limits(),&other[..],|_|true).await?;
    let old=db.workspace_revision_head(UID,&w).await?.ok_or(StoreError::Integrity)?;
    db.append_workspace_revision(UID,&w,Some(&old),"r2",false,&artifact("rev2",other),105).await?;
    assert!(db.read_indexed_text_chunk(UID,&scope,&head,1,100).await.is_err());
    db.revoke_attachment(UID,&scope,"a",d.content.hash,106).await?;
    db.close().await;let db=Instance::open(dir.path()).await?;
    assert!(db.read_attachment_content(UID,&scope,"a",None,d.content.hash,100).await.is_err());db.close().await;Ok(())
}
#[tokio::test]
async fn derivative_utf8_and_pdf_not_directly_indexed()->TestResult{
    let (_dir,mut db,w)=fixture().await?;let scope=PreferenceScope::Workspace(w.clone());let snapshot=revision(&mut db,&w).await?;
    let pdf=b"%PDF-declared opaque";let d=attachment(pdf,AttachmentMedia::Pdf);
    db.import_attachment(UID,&scope,&d,102,limits(),&pdf[..],|_|true).await?;
    assert!(db.index_attachment_text(UID,&scope,"src","a",None,0,&snapshot,100,100,103).await.is_err());
    let text=b"extracted text\n";let derivative=AttachmentDerivative{id:"ocr".into(),content:artifact("ocr-content",text),kind:DerivativeKind::Ocr,extractor_hash:[7;32]};
    db.import_attachment_derivative(UID,&scope,"a",&derivative,text.len() as u64,103,limits(),&text[..],|_|true).await?;
    let head=db.index_attachment_text(UID,&scope,"src","a",Some("ocr"),0,&snapshot,100,100,104).await?;
    assert_eq!(db.read_indexed_text_chunk(UID,&scope,&head,1,100).await?,"extracted text\n");
    db.revoke_attachment(UID,&scope,"a",d.content.hash,105).await?;
    assert!(db.read_attachment_content(UID,&scope,"a",Some("ocr"),derivative.content.hash,100).await.is_err());db.close().await;Ok(())
}

#[tokio::test]
async fn same_hash_revision_and_epoch_invalidate_index()->TestResult{
    let (dir,mut db,w)=fixture().await?;
    let scope=PreferenceScope::Workspace(w.clone());let s1=revision(&mut db,&w).await?;
    let data=b"one\ntwo\n";let d=attachment(data,AttachmentMedia::Text);
    db.import_attachment(UID,&scope,&d,102,limits(),&data[..],|_|true).await?;
    let h1=db.index_attachment_text(UID,&scope,"src","a",None,0,&s1,100,4,103).await?;
    assert_eq!(db.list_bound_retrieval_sources(UID,&scope,&s1,None,10).await?.records,vec![h1.clone()]);
    db.append_workspace_revision(UID,&w,Some(&s1.head),"r2",false,&ScheduleArtifact{id:"rev".into(),hash:s1.manifest_hash},104).await?;
    let s2=db.current_workspace_snapshot(UID,&scope).await?.ok_or(StoreError::Integrity)?;
    assert_eq!(s1.manifest_hash,s2.manifest_hash);assert_ne!(s1,s2);
    assert!(db.read_indexed_text_chunk(UID,&scope,&h1,1,100).await.is_err());
    assert!(db.list_bound_retrieval_sources(UID,&scope,&s1,None,10).await.is_err());
    assert!(db.list_bound_retrieval_sources(UID,&scope,&s2,None,10).await?.records.is_empty());
    assert!(db.index_attachment_text(UID,&scope,"src","a",None,1,&s1,100,4,105).await.is_err());
    let h2=db.index_attachment_text(UID,&scope,"src","a",None,1,&s2,100,4,105).await?;
    assert_eq!(db.read_indexed_text_chunk(UID,&scope,&h2,1,100).await?,"one\n");
    db.append_workspace_revision(UID,&w,Some(&s2.head),"r3",true,&ScheduleArtifact{id:"rev".into(),hash:s2.manifest_hash},106).await?;
    let s3=db.current_workspace_snapshot(UID,&scope).await?.ok_or(StoreError::Integrity)?;
    assert_eq!(s3.head.epoch,2);
    let h3=db.index_attachment_text(UID,&scope,"src","a",None,2,&s3,100,4,107).await?;
    db.close().await;let db=Instance::open(dir.path()).await?;
    assert!(db.read_indexed_text_chunk(UID,&scope,&h2,1,100).await.is_err());
    assert_eq!(db.read_indexed_text_chunk(UID,&scope,&h3,2,100).await?,"two\n");
    db.close().await;Ok(())
}

#[tokio::test]
async fn metadata_only_index_and_raw_attachment_read_are_not_payload_access()->TestResult{
    let (_dir,mut db,w)=fixture().await?;let scope=PreferenceScope::Workspace(w.clone());
    let snap=revision(&mut db,&w).await?;
    let data=b"one\n";let d=attachment(data,AttachmentMedia::Text);
    db.import_attachment(UID,&scope,&d,102,limits(),&data[..],|_|true).await?;
    let object=CasObject{namespace:CasNamespace::Attachment,id:d.content.id.clone()};
    assert!(db.read_cas_bytes(UID,&scope,&object,d.content.hash,100).await.is_err());
    assert_eq!(db.read_attachment_content(UID,&scope,"a",None,d.content.hash,100).await?,data);
    let draft=RetrievalDraft{source_id:"legacy".into(),attachment_id:"a".into(),derivative_id:None,source_hash:d.content.hash,workspace_revision_hash:snap.manifest_hash,bytes:4,chunks:vec![RetrievalChunk{start_byte:0,end_byte:4,start_line:1,end_line:1,hash:d.content.hash}]};
    let legacy=db.append_retrieval_source(UID,&scope,0,&draft,103).await?;
    assert!(db.read_indexed_text_chunk(UID,&scope,&legacy,1,100).await.is_err());
    assert!(db.list_bound_retrieval_sources(UID,&scope,&snap,None,10).await?.records.is_empty());
    let h=db.index_attachment_text(UID,&scope,"legacy","a",None,1,&snap,100,4,104).await?;
    db.revoke_attachment(UID,&scope,"a",d.content.hash,105).await?;
    assert!(db.read_indexed_text_chunk(UID,&scope,&h,1,100).await.is_err());
    assert!(db.read_attachment_content(UID,&scope,"a",None,d.content.hash,100).await.is_err());
    assert!(db.read_cas_bytes(UID,&scope,&object,d.content.hash,100).await.is_err());
    assert!(db.list_bound_retrieval_sources(UID,&scope,&snap,None,10).await?.records.is_empty());
    db.close().await;Ok(())
}
