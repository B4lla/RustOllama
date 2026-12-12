//! Direct, explicit local CAS observation for both native candidates.
use crate::{Locale, catalog_capture::Failure};
use ai_model_store::{Error, inventory::{self, BlobObservation, Inventory}};
use std::{ffi::OsString, io, path::PathBuf, sync::atomic::{AtomicBool, Ordering}};
const PAGE: usize=3;
#[derive(Clone)]
pub(crate) struct Request { root: PathBuf }
pub(crate) struct Snapshot { inventory: Inventory }
pub(crate) fn split_startup_args(mut args:Vec<OsString>)->io::Result<(Vec<OsString>,Option<Request>)>{
    let positions:Vec<_>=args.iter().enumerate().filter_map(|(i,a)|(a=="--model-store-view").then_some(i)).collect();
    if positions.is_empty(){return Ok((args,None));}
    let i=positions[0];
    let invalid=||io::Error::new(io::ErrorKind::InvalidInput,"--model-store-view requires an absolute existing store root before diagnostics");
    if positions.len()!=1||i==0||i.checked_add(2)!=Some(args.len()){return Err(invalid());}
    let tail=args.split_off(i);
    let [_,root]=tail.as_slice() else{return Err(invalid());};
    let root=PathBuf::from(root);
    if !root.is_absolute(){return Err(invalid());}
    Ok((args,Some(Request{root})))
}
fn error(e:Error)->Failure{
    match e{Error::Busy=>Failure::Busy,Error::Cancelled=>Failure::Cancelled,Error::Limit=>Failure::Limit,
        Error::UnsafePath=>Failure::UnsafeFile,Error::Io(_)=>Failure::Io,_=>Failure::Invalid}
}
impl Request{
    pub(crate) fn root(&self)->&std::path::Path{&self.root}
    pub(crate) fn run(self,cancel:&AtomicBool)->Result<Snapshot,Failure>{
        let inventory=inventory::inspect(&self.root,||!cancel.load(Ordering::Acquire)).map_err(error)?;
        crate::catalog_capture::check(cancel)?;
        Ok(Snapshot{inventory})
    }
}
fn tr(locale:Locale,en:&'static str,es:&'static str)->&'static str{match locale{Locale::En=>en,Locale::Es=>es}}
pub(crate) fn header(locale:Locale)->&'static str{
    tr(locale,"Local model store · direct read-only observation","Almacén local de modelos · consulta directa de solo lectura")
}
impl Snapshot{
    pub(crate) fn next(&self,start:usize)->Option<usize>{start.checked_add(PAGE).filter(|&n|n<self.inventory.entries.len())}
    pub(crate) fn previous(&self,start:usize)->Option<usize>{(start>=PAGE&&start<self.inventory.entries.len()&&start%PAGE==0).then(||start-PAGE)}
    pub(crate) fn lines(&self,locale:Locale,start:usize)->Vec<String>{
        let mut rows=vec![header(locale).into(),
            format!("{}: {}; {}: {}; {}: {}",tr(locale,"Manifest records","Registros de manifiestos"),self.inventory.entries.len(),
                tr(locale,"Blob files","Archivos blob"),self.inventory.blob_count,
                tr(locale,"Observed blob bytes","Bytes de blobs observados"),self.inventory.committed_blob_bytes)];
        let end=start.saturating_add(PAGE).min(self.inventory.entries.len());
        if let Some(entries)=self.inventory.entries.get(start..end){
            for (i,e) in entries.iter().enumerate(){
                let status=match e.blob{
                    BlobObservation::SizeMatches=>tr(locale,"size matches; hash not checked","tamaño coincide; hash no comprobado"),
                    BlobObservation::Missing=>tr(locale,"blob missing","blob ausente"),
                    BlobObservation::SizeMismatch=>tr(locale,"size mismatch","tamaño no coincide"),
                };
                let context=e.context_length.map_or_else(||tr(locale,"unknown","desconocido").into(),|n|n.to_string());
                let file_type=e.file_type.map_or_else(||tr(locale,"unknown","desconocido").into(),|n|n.to_string());
                rows.push(format!("{} {}: {}",tr(locale,"Manifest","Manifiesto"),start+i+1,e.manifest_sha256));
                rows.push(format!("{} B · GGUF {} · {} {} · {} {} · {} {} · {status}",e.declared_bytes,e.gguf_version,
                    tr(locale,"tensors","tensores"),e.tensors,tr(locale,"declared context","contexto declarado"),context,
                    tr(locale,"file type","tipo de archivo"),file_type));
            }
        }
        rows.push(tr(locale,"Manifest hashes checked; no blob rehash, activation, model compatibility or permission.",
            "Hashes de manifiestos comprobados; sin rehash de blobs, activación, compatibilidad de modelos ni permiso.").into());
        rows
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn startup_passive_and_absolute()->io::Result<()>{
        let dir=tempfile::tempdir()?;
        let args=vec!["fixtures".into(),"--model-store-view".into(),dir.path().as_os_str().to_owned()];
        let (rest,Some(request))=split_startup_args(args)? else{panic!("missing request");};
        assert_eq!(rest,vec![OsString::from("fixtures")]);
        assert!(matches!(request.run(&AtomicBool::new(true)),Err(Failure::Cancelled)));
        assert!(!dir.path().join("model-store.lock").exists());
        assert!(split_startup_args(vec!["fixtures".into(),"--model-store-view".into(),"relative".into()]).is_err());
        Ok(())
    }
    #[test]
    fn busy_distinct(){assert_eq!(error(Error::Busy),Failure::Busy);}
    #[test]
    fn projection_distinguishes_size_and_hash(){
        let entry=inventory::Entry{manifest_sha256:"a".repeat(64),declared_bytes:4,blob:BlobObservation::SizeMatches,
            gguf_version:3,tensors:1,context_length:None,file_type:None};
        let snap=Snapshot{inventory:Inventory{entries:vec![entry;4],committed_blob_bytes:4,blob_count:1}};
        assert_eq!(snap.next(0),Some(3));assert_eq!(snap.previous(3),Some(0));assert_eq!(snap.next(3),None);
        let text=snap.lines(Locale::En,3).join(" ");
        assert!(text.contains("size matches; hash not checked"));assert!(text.contains("declared context unknown"));
    }
}
