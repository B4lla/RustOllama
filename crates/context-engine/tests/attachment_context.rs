#![allow(clippy::unwrap_used,clippy::expect_used)]
use ai_context_engine::{Scope,Category,Confidentiality,attachment_context as c,document_attachments as d};
use ai_context_engine::retrieval::{Label,SourceRef,content_hash};
use ai_domain::{OwnerId,WorkspaceId,ConversationId,EvidenceId,Observation};
fn scope()->Scope{Scope{owner:OwnerId::parse("owner").unwrap(),workspace:WorkspaceId::parse("ws").unwrap(),project:None,conversation:ConversationId::parse("chat").unwrap()}}
fn source(name:&str,data:&[u8])->SourceRef{SourceRef{label:Label::parse(name).unwrap(),hash:content_hash(data)}}
fn grant<'a>(s:&'a Scope,r:&'a SourceRef)->d::Grant<'a>{d::Grant{scope:s,revision:1,source:r,admission:d::AdmissionState::ApprovedLocal}}
fn limits()->d::Limits{d::Limits{original_bytes:128,page_bytes:64,aggregate_bytes:128,pages:8}}
fn evidence()->EvidenceId{EvidenceId::parse("evidence-1").unwrap()}
const PDF:&[u8]=b"%PDF-1.7 fixture";
#[test]
fn ocr_context_is_local_data_with_unknown_tokens_and_exact_derivative_hash(){
    let s=scope();let r=source("a.pdf",PDF);let mut g=grant(&s,&r);
    let mut doc=d::Document::new(&s,1,&r,&g,d::Media::Pdf,PDF,limits()).unwrap();
    doc.import(&g,d::Location::Page(1),d::Extractor{executable_hash:[1;32],configuration_hash:[2;32],method:d::Method::Ocr},r.hash,"hello α".as_bytes()).unwrap();
    let x=c::document(&doc,&g,d::Location::Page(1),0..5,5,evidence()).unwrap();
    assert_eq!(x.origin(),c::Origin::PageOcr(1));assert_eq!(x.text(),"hello");assert_eq!(x.original(),&r);
    assert_eq!(x.item().category,Category::Attachment);assert_eq!(x.item().confidentiality,Confidentiality::LocalOnly);
    assert_eq!(x.item().content,content_hash(b"hello"));assert_eq!(x.item().tokens,Observation::Unknown);
    assert_eq!(c::document(&doc,&g,d::Location::Page(1),0..5,4,evidence()).err(),Some(c::Error::Capacity));
    assert_eq!(c::document(&doc,&g,d::Location::Page(1),6..7,4,evidence()).err(),Some(c::Error::Invalid));
    g.admission=d::AdmissionState::Revoked;
    assert_eq!(c::document(&doc,&g,d::Location::Page(1),0..5,5,evidence()).err(),Some(c::Error::Document(d::Error::Denied)));
}
#[test]
fn context_identity_distinguishes_pages_and_methods(){
    let s=scope();let r=source("a.pdf",PDF);let g=grant(&s,&r);
    let mut doc=d::Document::new(&s,1,&r,&g,d::Media::Pdf,PDF,limits()).unwrap();
    for (n,m) in [(1,d::Method::PdfText),(2,d::Method::Ocr)]{
        doc.import(&g,d::Location::Page(n),d::Extractor{executable_hash:[1;32],configuration_hash:[2;32],method:m},r.hash,b"hello").unwrap();
    }
    let a=c::document(&doc,&g,d::Location::Page(1),0..5,5,evidence()).unwrap();
    let b=c::document(&doc,&g,d::Location::Page(2),0..5,5,evidence()).unwrap();
    assert_ne!(a.item().id,b.item().id);assert_ne!(a.provenance(),b.provenance());assert_eq!(a.item().content,b.item().content);
}
#[cfg(feature="ocr-lab")]
#[test]
fn untrusted_raster_and_ocr_rejected_before_path_access(){
    use ai_context_engine::{ocr_extractor as o,pdf_extractor::InputTrust,image_attachments as im};
    use std::path::Path;
    let s=scope();let r=source("a.pdf",PDF);let g=grant(&s,&r);
    let doc=d::Document::new(&s,1,&r,&g,d::Media::Pdf,PDF,limits()).unwrap();
    let img=im::Limits{encoded_bytes:128,pixels:100,edge:10,decoder_alloc:1024};
    let process=o::ProcessLimits{timeout_ms:1000,output_bytes:64};
    let prog=||o::Program{path:Path::new("missing"),hash:[1;32]};
    let opts=o::OcrOptions{language:o::Language::Spanish,traineddata_hash:[2;32],segmentation:o::Segmentation::SingleBlock,process};
    assert_eq!(o::RasterPlan::prepare(&doc,&g,1,InputTrust::Untrusted,prog(),Path::new("missing"),10,img,process).err(),Some(o::Error::Denied));
    assert_eq!(o::OcrPlan::image(&doc,&g,InputTrust::Untrusted,prog(),Path::new("missing"),img,opts).err(),Some(o::Error::Denied));
}
#[cfg(feature="fts-lab")]
#[tokio::test]
async fn document_bridge_revalidates_fts_selection_and_revocation(){
    use ai_context_engine::persistent_retrieval as p;
    use ai_context_engine::retrieval::{Limits,QueryBudget,Admission};
    use sqlx::{Connection,SqliteConnection};
    let s=scope();let r=source("a.pdf",PDF);let mut g=grant(&s,&r);
    let mut doc=d::Document::new(&s,1,&r,&g,d::Media::Pdf,PDF,limits()).unwrap();
    doc.import(&g,d::Location::Page(1),d::Extractor{executable_hash:[1;32],configuration_hash:[2;32],method:d::Method::Ocr},r.hash,b"hello").unwrap();
    let mut i=p::IndexDb::create(SqliteConnection::connect("sqlite::memory:").await.unwrap(),s.clone(),Limits{source_bytes:128,index_bytes:512,chunk_bytes:64,chunk_lines:2,sources:8,chunks:16}).await.unwrap();
    let (reference,rev)=i.index_document_part(&doc,&g,d::Location::Page(1),0,None,||false).await.unwrap();
    assert_eq!(rev,1);assert_eq!(reference.original,r);
    let pg=p::Grant{scope:&s,reference:&reference,admission:Admission::ApprovedLocalText};
    let sel=i.search(&s,1,&[pg],None,"hello",QueryBudget{bytes:64,chunks:4},||false).await.unwrap();
    let item=i.document_context(&doc,&g,d::Location::Page(1),&sel,0,64,evidence()).await.unwrap();
    assert_eq!(item.text(),"hello");assert_eq!(item.provenance(),reference.provenance);
    g.admission=d::AdmissionState::Revoked;
    assert!(i.document_context(&doc,&g,d::Location::Page(1),&sel,0,64,evidence()).await.is_err());
    assert_eq!(i.withdraw_original(&s,1,&r).await,Ok((2,1)));
}
