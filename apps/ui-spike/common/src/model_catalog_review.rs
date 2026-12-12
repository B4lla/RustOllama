//! Read the existing F03 versioned reference catalog and verify one selected blob.
//! No import, deletion, reference mutation, model loading or execution authority.
use crate::{Locale,catalog_capture::{self,Failure}};
use ai_model_store::{Store,Error,catalog::{ReferenceHead,CatalogPage,CatalogFilter,BlobObservation}};
use std::{path::Path,sync::atomic::{AtomicBool,Ordering}};
const PAGE:usize=8;
const TAGS:usize=4;
const MAX_VERIFY:u64=32*1024*1024*1024;
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub(crate) enum Filter{All,Tagged,Pinned}
impl Filter{
    fn wire(self)->CatalogFilter{CatalogFilter{architecture:None,tagged_only:self==Self::Tagged,pinned_only:self==Self::Pinned}}
    fn label(self,l:Locale)->&'static str{match self{Self::All=>tr(l,"All","Todos"),Self::Tagged=>tr(l,"Tagged","Etiquetados"),Self::Pinned=>tr(l,"Pinned","Fijados")}}
}
#[derive(Debug,Clone,PartialEq,Eq)]
pub(crate) enum Query{
    Page{filter:Filter,head:Option<ReferenceHead>,after:Option<String>},
    Verify{head:ReferenceHead,id:String,bytes:u64},
}
impl Query{pub(crate) fn first(filter:Filter)->Self{Self::Page{filter,head:None,after:None}}}
pub(crate) enum Snapshot{
    Page{filter:Filter,page:CatalogPage},
    Verified{head:ReferenceHead,id:String,bytes:u64,blob:String},
}
fn error(e:Error)->Failure{match e{
    Error::Busy=>Failure::Busy,Error::Cancelled=>Failure::Cancelled,Error::Limit=>Failure::Limit,
    Error::Stale=>Failure::Changed,Error::UnsafePath=>Failure::UnsafeFile,Error::Io(_)=>Failure::Io,_=>Failure::Invalid,
}}
fn hash_ok(id:&str)->bool{id.len()==64&&id.bytes().all(|b|b.is_ascii_digit()||matches!(b,b'a'..=b'f'))}
fn check_page(p:&CatalogPage,head:&ReferenceHead,after:Option<&str>)->Result<(),Failure>{
    if &p.head!=head||p.rows.len()>PAGE||p.rows.iter().any(|r|!hash_ok(&r.manifest_sha256)||r.hash_verified||r.runtime_validated)
        ||p.rows.windows(2).any(|p|p[0].manifest_sha256>=p[1].manifest_sha256)
        ||p.rows.first().is_some_and(|r|after.is_some_and(|a|r.manifest_sha256.as_str()<=a)){
        return Err(Failure::Invalid);
    }
    if let Some(next)=&p.next{
        if p.rows.len()!=PAGE||p.rows.last().map(|r|&r.manifest_sha256)!=Some(next){return Err(Failure::Invalid);}
    }
    Ok(())
}
pub(crate) fn run(root:&Path,query:Query,cancel:&AtomicBool)->Result<Snapshot,Failure>{
    catalog_capture::check(cancel)?;
    if !root.is_absolute(){return Err(Failure::UnsafeFile);}
    let store=Store::open_existing(root).map_err(error)?;
    let current=store.reference_summary().map_err(error)?.head;
    catalog_capture::check(cancel)?;
    let result=match query{
        Query::Page{filter,head,after}=>{
            if after.as_deref().is_some_and(|s|!hash_ok(s))||head.is_none()!=after.is_none(){return Err(Failure::Invalid);}
            if head.as_ref().is_some_and(|h|h!=&current){return Err(Failure::Changed);}
            let mut page=store.catalog_page(&current,&filter.wire(),after.as_deref(),PAGE).map_err(error)?;
            check_page(&page,&current,after.as_deref())?;
            // Do not retain potentially private source labels in UI snapshots.
            for row in &mut page.rows{row.manifest.source=None;}
            Snapshot::Page{filter,page}
        }
        Query::Verify{head,id,bytes}=>{
            if head!=current{return Err(Failure::Changed);}
            if !hash_ok(&id)||bytes==0||bytes>MAX_VERIFY{return Err(Failure::Invalid);}
            let m=store.inspect(&id).map_err(error)?;
            if m.bytes!=bytes{return Err(Failure::Changed);}
            let m=store.verify_bounded_with_progress(&id,bytes,|_|!cancel.load(Ordering::Acquire)).map_err(error)?;
            if m.bytes!=bytes||!hash_ok(&m.blob_sha256){return Err(Failure::Invalid);}
            Snapshot::Verified{head:current,id,bytes,blob:m.blob_sha256}
        }
    };
    catalog_capture::check(cancel)?;
    drop(store);Ok(result)
}
fn tr(l:Locale,en:&'static str,es:&'static str)->&'static str{match l{Locale::En=>en,Locale::Es=>es}}
fn label(value:&str)->String{
    let mut out=String::new();
    for c in value.chars(){let s=c.escape_default().to_string();if out.len()+s.len()>96{out.push('…');break;}out.push_str(&s);}
    out
}
fn flag(l:Locale,yes:bool)->&'static str{if yes{tr(l,"yes","sí")}else{tr(l,"no","no")}}
impl Snapshot{
    pub(crate) fn count(&self)->usize{match self{Self::Page{page,..}=>page.rows.len(),_=>0}}
    pub(crate) fn next(&self)->Option<Query>{
        let Self::Page{filter,page}=self else{return None;};
        Some(Query::Page{filter:*filter,head:Some(page.head.clone()),after:Some(page.next.clone()?)})
    }
    pub(crate) fn verify(&self,index:usize)->Option<Query>{
        let Self::Page{page,..}=self else{return None;};let r=page.rows.get(index)?;
        (r.observation==BlobObservation::PresentSizeMatches&&r.manifest.bytes>0&&r.manifest.bytes<=MAX_VERIFY)
            .then(||Query::Verify{head:page.head.clone(),id:r.manifest_sha256.clone(),bytes:r.manifest.bytes})
    }
    pub(crate) fn lines(&self,l:Locale,selected:Option<usize>)->Vec<String>{
        match self{
            Self::Verified{head,id,bytes,blob}=>vec![
                format!("{}: {}",tr(l,"Reference generation","Generación de referencias"),head.generation),
                format!("{}: {id}",tr(l,"Manifest","Manifiesto")),
                format!("{}: {blob}",tr(l,"Verified blob SHA-256","SHA-256 del blob verificado")),
                format!("{}: {bytes} B",tr(l,"Verified bytes","Bytes verificados")),
                tr(l,"Complete size and SHA-256 matched at read time. No publisher trust, runtime compatibility, load or permission.",
                    "Tamaño completo y SHA-256 coincidieron durante la lectura. Sin confianza del publicador, compatibilidad de runtime, carga ni permiso.").into(),
            ],
            Self::Page{filter,page}=>{
                let mut rows=vec![format!("{}: {} · {}: {}",tr(l,"Reference generation","Generación de referencias"),page.head.generation,tr(l,"Filter","Filtro"),filter.label(l))];
                for (i,r) in page.rows.iter().enumerate(){
                    let m=&r.manifest;
                    rows.push(format!("{}{} · {}",if selected==Some(i){"▸ "}else{""},m.metadata.name.as_deref().map_or_else(||tr(l,"Unnamed model","Modelo sin nombre").into(),label),r.manifest_sha256));
                    let state=match r.observation{
                        BlobObservation::PresentSizeMatches=>tr(l,"size matches, hash unverified","tamaño coincide, hash no verificado"),
                        BlobObservation::Missing=>tr(l,"missing blob","blob ausente"),
                        BlobObservation::SizeMismatch=>tr(l,"size mismatch","tamaño no coincide"),
                    };
                    rows.push(format!("{} B · GGUF {} · {} · {}: {} · {state}",m.bytes,m.metadata.version,
                        m.metadata.architecture.as_deref().map_or_else(||tr(l,"Unknown architecture","Arquitectura desconocida").into(),label),
                        tr(l,"Declared context","Contexto declarado"),m.metadata.context_length.map_or_else(||"—".into(),|n|n.to_string())));
                    let tags=r.current_tags.iter().take(TAGS).map(|t|label(t)).collect::<Vec<_>>().join(", ");
                    rows.push(format!("{}: {} ({}) · {}: {} · {}: {} · {}: {}",tr(l,"Tags","Etiquetas"),tags,r.current_tags.len(),
                        tr(l,"Pinned","Fijado"),flag(l,r.pinned),tr(l,"Held","Retenido por uso"),flag(l,r.held),tr(l,"History retained","Historial retenido"),flag(l,r.retained_history)));
                }
                if page.rows.is_empty(){rows.push(tr(l,"No models on this page","No hay modelos en esta página").into());}
                rows.push(tr(l,"Reference head pinned between pages; independent store reads. No model activation. Source and credentials omitted.",
                    "Generación de referencias fijada entre páginas; lecturas independientes. Sin activar modelos. Fuente y credenciales omitidas.").into());
                rows
            }
        }
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn cancelled_and_invalid_paths_do_not_initialize(){
        assert!(matches!(run(Path::new("relative"),Query::first(Filter::All),&AtomicBool::new(true)),Err(Failure::Cancelled)));
        assert!(matches!(run(Path::new("relative"),Query::first(Filter::All),&AtomicBool::new(false)),Err(Failure::UnsafeFile)));
        assert!(!label("a\n\u{202e}").contains('\n'));
    }
    #[test]fn tagged_model_verifies_exact_blob_and_rejects_changed_reference_head()->std::io::Result<()>{
        use sha2::{Digest,Sha256};
        let dir=tempfile::tempdir()?;
        #[cfg(unix)] {use std::os::unix::fs::PermissionsExt;std::fs::set_permissions(dir.path(),std::fs::Permissions::from_mode(0o700))?;}
        let store=Store::open(dir.path()).map_err(std::io::Error::other)?;
        let body=b"synthetic model bytes";let blob=format!("{:x}",Sha256::digest(body));
        let raw=serde_json::to_vec(&serde_json::json!({"schema":1,"blob_sha256":blob,"bytes":body.len(),
            "metadata":{"version":3,"tensors":1,"entries":0,"name":"test","architecture":null,"license":null,"file_type":null,"context_length":null},
            "source":"private-source","matched_expected_checksum":false}))?;
        let id=format!("{:x}",Sha256::digest(&raw));
        std::fs::write(dir.path().join("blobs").join(&blob),body)?;
        std::fs::write(dir.path().join("manifests").join(&id),raw)?;
        store.tag("test",&id).map_err(std::io::Error::other)?;drop(store);
        let cancel=AtomicBool::new(false);
        let snapshot=run(dir.path(),Query::first(Filter::Tagged),&cancel).map_err(|_|std::io::Error::other("tagged page"))?;
        assert_eq!(snapshot.count(),1);
        assert!(snapshot.lines(Locale::En,Some(0)).join(" ").contains("test"));
        assert!(!snapshot.lines(Locale::En,Some(0)).join(" ").contains("private-source"));
        let query=snapshot.verify(0).ok_or_else(||std::io::Error::other("verify query"))?;
        assert!(matches!(run(dir.path(),query.clone(),&cancel),Ok(Snapshot::Verified{blob:b,..}) if b==blob));
        let store=Store::open_existing(dir.path()).map_err(std::io::Error::other)?;
        store.tag("second",&id).map_err(std::io::Error::other)?;drop(store);
        assert!(matches!(run(dir.path(),query,&cancel),Err(Failure::Changed)));Ok(())
    }
    #[test]fn empty_existing_catalog_is_not_a_verified_model()->std::io::Result<()>{
        let dir=tempfile::tempdir()?;
        #[cfg(unix)] {use std::os::unix::fs::PermissionsExt;std::fs::set_permissions(dir.path(),std::fs::Permissions::from_mode(0o700))?;}
        let store=Store::open(dir.path()).map_err(std::io::Error::other)?;drop(store);
        let snap=run(dir.path(),Query::first(Filter::All),&AtomicBool::new(false)).map_err(|_|std::io::Error::other("catalog"))?;
        assert_eq!(snap.count(),0);assert!(snap.next().is_none());assert!(snap.verify(0).is_none());
        let stale=Query::Page{filter:Filter::All,head:Some(ReferenceHead{generation:1,sha256:Some("a".repeat(64))}),after:Some("b".repeat(64))};
        assert!(matches!(run(dir.path(),stale,&AtomicBool::new(false)),Err(Failure::Changed)));Ok(())
    }
}
