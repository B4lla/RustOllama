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
async fn revision(db:&mut Instance,w:&WorkspaceId)->std::result::Result<[u8;32],Box<dyn Error>>{
    let data=b"workspace manifest";let b=blob(data);let scope=PreferenceScope::Workspace(w.clone());
    db.import_cas_bytes(UID,&scope,&CasObject{namespace:CasNamespace::Revision,id:"rev".into()},b,100,false,limits(),&data[..],|_|true).await?;
    db.append_workspace_revision(UID,w,None,"r1",false,&artifact("rev",data),101).await?;Ok(b.hash)
}
fn attachment(data:&[u8],media:AttachmentMedia)->AttachmentDraft{AttachmentDraft{id:"a".into(),content:artifact("a-content",data),bytes:data.len() as u64,media}}
#[tokio::test]
async fn text_ranges_and_revocation()->TestResult{
    let (dir,mut db,w)=fixture().await?;let scope=PreferenceScope::Workspace(w.clone());let hash=revision(&mut db,&w).await?;
    let bad=[0xff,0xfe];assert!(db.import_attachment(UID,&scope,&attachment(&bad,AttachmentMedia::Text),102,limits(),&bad[..],|_|true).await.is_err());
    let data="uno\r\ndos ñ\nfin".as_bytes();let d=attachment(data,AttachmentMedia::Text);
    db.import_attachment(UID,&scope,&d,102,limits(),data,|_|true).await?;
    db.import_attachment(UID,&scope,&d,102,limits(),data,|_|true).await?;
    assert!(db.index_attachment_text(UID,&scope,"src","a",None,0,hash,100,3,103).await.is_err());
    let head=db.index_attachment_text(UID,&scope,"src","a",None,0,hash,100,8,103).await?;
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
    let (_dir,mut db,w)=fixture().await?;let scope=PreferenceScope::Workspace(w.clone());let hash=revision(&mut db,&w).await?;
    let pdf=b"%PDF-declared opaque";let d=attachment(pdf,AttachmentMedia::Pdf);
    db.import_attachment(UID,&scope,&d,102,limits(),&pdf[..],|_|true).await?;
    assert!(db.index_attachment_text(UID,&scope,"src","a",None,0,hash,100,100,103).await.is_err());
    let text=b"extracted text\n";let derivative=AttachmentDerivative{id:"ocr".into(),content:artifact("ocr-content",text),kind:DerivativeKind::Ocr,extractor_hash:[7;32]};
    db.import_attachment_derivative(UID,&scope,"a",&derivative,text.len() as u64,103,limits(),&text[..],|_|true).await?;
    let head=db.index_attachment_text(UID,&scope,"src","a",Some("ocr"),0,hash,100,100,104).await?;
    assert_eq!(db.read_indexed_text_chunk(UID,&scope,&head,1,100).await?,"extracted text\n");
    db.revoke_attachment(UID,&scope,"a",d.content.hash,105).await?;
    assert!(db.read_attachment_content(UID,&scope,"a",Some("ocr"),derivative.content.hash,100).await.is_err());db.close().await;Ok(())
}
