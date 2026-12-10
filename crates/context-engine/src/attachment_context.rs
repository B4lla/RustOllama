//! Explicit local context handoff for verified attachment derivatives.
//! Content remains untrusted data; no prompt construction, tokenizer, export
//! consent, or automatic ledger mutation.
use crate::{Category,Confidentiality,Hash,Item,Scope,document_attachments as d,text_attachments as t};
use crate::retrieval::{SourceRef,content_hash};
use ai_domain::{EvidenceId,Observation};
use sha2::{Digest,Sha256};
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum Error{Invalid,Stale,Capacity,Document(d::Error),Text(t::Error)}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum Origin{DecodedText(t::Encoding),PdfPageText(u32),PageOcr(u32),ImageOcr,ImageCaption}
/// No Debug: text is confidential. Hash and range refer to derivative UTF-8,
/// never PDF coordinates or original UTF-16 bytes. Caption is not OCR.
pub struct Prepared<'a>{scope:Scope,revision:u64,original:SourceRef,derivative:SourceRef,origin:Origin,provenance:Hash,text:&'a str,item:Item}
impl<'a> Prepared<'a>{
    pub fn scope(&self)->&Scope{&self.scope}
    pub fn revision(&self)->u64{self.revision}
    pub fn original(&self)->&SourceRef{&self.original}
    pub fn derivative(&self)->&SourceRef{&self.derivative}
    pub fn origin(&self)->Origin{self.origin}
    pub fn provenance(&self)->Hash{self.provenance}
    pub fn item(&self)->&Item{&self.item}
    pub fn text(&self)->&'a str{self.text}
    pub fn into_item(self)->Item{self.item}
}
fn field(h:&mut Sha256,b:&[u8]){h.update((b.len() as u64).to_le_bytes());h.update(b);}
pub(crate) fn document_provenance(d:&d::Derivative)->Hash{
    let mut h=Sha256::new();h.update(b"f09-document-provenance-v1");
    match d.location{d::Location::Page(n)=>{h.update([1]);h.update(n.to_le_bytes());},d::Location::Image=>h.update([2])}
    h.update([match d.extractor.method{d::Method::PdfText=>1,d::Method::Ocr=>2,d::Method::Caption=>3}]);
    h.update(d.extractor.executable_hash);h.update(d.extractor.configuration_hash);h.finalize().into()
}
pub(crate) fn text_provenance(l:&t::Lineage)->Hash{
    let mut h=Sha256::new();h.update(b"f09-text-provenance-v1");
    h.update([match l.encoding{t::Encoding::Utf8=>1,t::Encoding::Utf8Bom=>2,t::Encoding::Utf16Le=>3,t::Encoding::Utf16Be=>4}]);
    h.update([match l.kind{t::Kind::Text=>1,t::Kind::Code=>2,t::Kind::Log=>3}]);
    h.update((l.input_bytes as u64).to_le_bytes());h.update((l.output_bytes as u64).to_le_bytes());h.finalize().into()
}
fn prepare<'a>(scope:&Scope,revision:u64,original:&SourceRef,derivative:&SourceRef,origin:Origin,provenance:Hash,
    text:&'a str,range:std::ops::Range<usize>,max_bytes:usize,evidence:EvidenceId)->Result<Prepared<'a>,Error>{
    if content_hash(text.as_bytes())!=derivative.hash{return Err(Error::Stale);}
    let fragment=text.get(range.clone()).ok_or(Error::Invalid)?;
    if fragment.is_empty()||max_bytes==0{return Err(Error::Invalid);}
    if fragment.len()>max_bytes{return Err(Error::Capacity);}
    let hash=content_hash(fragment.as_bytes());let mut h=Sha256::new();h.update(b"f09-attachment-context-v1");
    for id in [scope.owner.as_str(),scope.workspace.as_str(),scope.project.as_ref().map_or("",|p|p.as_str()),scope.conversation.as_str()]{field(&mut h,id.as_bytes());}
    field(&mut h,original.label.as_str().as_bytes());h.update(original.hash);
    field(&mut h,derivative.label.as_str().as_bytes());h.update(derivative.hash);h.update(provenance);h.update(revision.to_le_bytes());
    h.update((range.start as u64).to_le_bytes());h.update((range.end as u64).to_le_bytes());
    let id=format!("attachment-{:x}",h.finalize());
    let item=Item{id,category:Category::Attachment,content:hash,origin:evidence,bytes:fragment.len() as u64,
        pinned:false,critical:false,confidentiality:Confidentiality::LocalOnly,sources:Vec::new(),tokens:Observation::Unknown};
    Ok(Prepared{scope:scope.clone(),revision,original:original.clone(),derivative:derivative.clone(),origin,provenance,text:fragment,item})
}
pub fn document<'a>(doc:&'a d::Document,grant:&d::Grant<'_>,location:d::Location,range:std::ops::Range<usize>,
    max_bytes:usize,evidence:EvidenceId)->Result<Prepared<'a>,Error>{
    let part=doc.derivative(grant,location).map_err(Error::Document)?;
    let origin=match(location,part.extractor.method){
        (d::Location::Page(n),d::Method::PdfText)=>Origin::PdfPageText(n),
        (d::Location::Page(n),d::Method::Ocr)=>Origin::PageOcr(n),
        (d::Location::Image,d::Method::Ocr)=>Origin::ImageOcr,
        (d::Location::Image,d::Method::Caption)=>Origin::ImageCaption,
        _=>return Err(Error::Invalid),
    };
    let text=doc.preview(grant,location,doc.limits().page_bytes).map_err(Error::Document)?;
    prepare(doc.scope(grant).map_err(Error::Document)?,doc.revision(),&part.original,&part.reference,origin,document_provenance(part),text,range,max_bytes,evidence)
}
pub fn decoded_text<'a>(attachment:&'a t::TextAttachment,grant:&t::Grant<'_>,range:std::ops::Range<usize>,
    max_bytes:usize,evidence:EvidenceId)->Result<Prepared<'a>,Error>{
    let l=attachment.lineage(grant).map_err(Error::Text)?;
    let text=attachment.verified_text(grant,l.output_bytes.max(1)).map_err(Error::Text)?;
    prepare(grant.scope,grant.revision,&l.original,&l.derivative,Origin::DecodedText(l.encoding),text_provenance(l),text,range,max_bytes,evidence)
}
