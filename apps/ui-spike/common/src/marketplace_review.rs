//! Offline metadata-only cache review. The cache digest is an explicit
//! operator-selected namespace, not a canonical F01 owner binding.
use crate::{Locale,Panel,catalog_capture::{self,Failure}};
use ai_persistence::{review_marketplace_cache,StoreError,marketplace_cache::{Kind,Snapshot as CacheSnapshot}};
use ai_tool_broker::marketplace_catalog as connectors;
use ai_model_store::marketplace as models;
use std::{ffi::OsString,io,path::PathBuf,sync::atomic::AtomicBool,time::{SystemTime,UNIX_EPOCH}};
const PAGE:usize=8;
#[derive(Clone)]
pub(crate) struct Config{file:PathBuf,owner:[u8;32]}
fn digest(s:&str)->Option<[u8;32]>{
    if s.len()!=64||!s.bytes().all(|b|b.is_ascii_digit()||matches!(b,b'a'..=b'f')){return None;}
    let mut h=[0;32];for(i,b)in h.iter_mut().enumerate(){*b=u8::from_str_radix(&s[i*2..i*2+2],16).ok()?;}
    (h!=[0;32]).then_some(h)
}
pub(crate) fn split_startup_args(mut args:Vec<OsString>)->io::Result<(Vec<OsString>,Option<Config>)>{
    let positions:Vec<_>=args.iter().enumerate().filter_map(|(i,a)|(a=="--marketplace-cache").then_some(i)).collect();
    if positions.is_empty(){return Ok((args,None));}
    let invalid=||io::Error::new(io::ErrorKind::InvalidInput,"--marketplace-cache requires an absolute standalone cache file and cache owner digest");
    let i=positions[0];
    if positions.len()!=1||i==0||i.checked_add(3)!=Some(args.len()){return Err(invalid());}
    let tail=args.split_off(i);
    let [_,file,owner]=tail.as_slice()else{return Err(invalid());};
    let file=PathBuf::from(file);
    if !file.is_absolute()||file.file_name().is_none(){return Err(invalid());}
    let owner=digest(owner.to_str().ok_or_else(invalid)?).ok_or_else(invalid)?;
    Ok((args,Some(Config{file,owner})))
}
enum Row{
    Connector{id:String,version:String,publisher:String,license:String,origin:connectors::Origin,channel:connectors::Channel,risk:connectors::Risk,capabilities:usize,seed:Option<&'static connectors::initial::Profile>},
    Model{id:String,version:String,variant:String,publisher:String,license:String,architecture:String,quantization:String,bytes:u64,context:Option<u64>,parameters:Option<u64>,vision:models::Capability,tools:models::Capability},
}
impl Row{
    fn includes(&self,filter:u8)->bool{match (self,filter){
        (_,0)=>true,
        (Self::Connector{channel,..},1)=>*channel==connectors::Channel::RemoteHttp,
        (Self::Connector{risk,..},2)=>*risk==connectors::Risk::ReadOnly,
        (Self::Model{vision,..},1)=>*vision==models::Capability::ClaimedYes,
        (Self::Model{tools,..},2)=>*tools==models::Capability::ClaimedYes,
        _=>false,
    }}
}
pub(crate) struct Snapshot{kind:Kind,generation:u64,fetched:u64,expires:u64,observed:u64,rows:Vec<Row>,present:bool}
fn error(e:StoreError)->Failure{match e{
    StoreError::Busy=>Failure::Busy,StoreError::UnsafePath=>Failure::UnsafeFile,StoreError::SourceChanged=>Failure::Changed,
    StoreError::MissingDatabase|StoreError::Io(_)|StoreError::Sql(_)=>Failure::Io,_=>Failure::Invalid,
}}
fn label(value:&str)->String{
    let mut out=String::new();
    for c in value.chars(){let s=c.escape_default().to_string();if out.len()+s.len()>128{out.push('…');break;}out.push_str(&s);}out
}
fn decode(kind:Kind,raw:Option<CacheSnapshot>,now:u64,cancel:&AtomicBool)->Result<Snapshot,Failure>{
    catalog_capture::check(cancel)?;
    let Some(raw)=raw else{return Ok(Snapshot{kind,generation:0,fetched:0,expires:0,observed:now,rows:vec![],present:false});};
    if raw.fetched_ms>now{return Err(Failure::Invalid);}
    let mut rows=Vec::new();
    match kind{
        Kind::Connectors=>{
            for e in connectors::inspect_cache(&raw.bytes,raw.hash).map_err(|_|Failure::Invalid)?{
                catalog_capture::check(cancel)?;
                let seed=if connectors::initial::matches(&e).is_ok(){connectors::initial::profile(&e.key.id)}else{None};
                rows.push(Row::Connector{id:label(&e.key.id),version:label(&e.key.version),publisher:label(&e.publisher),license:label(&e.license),
                    origin:e.source,channel:e.channel,risk:e.risk,capabilities:e.capabilities.len(),seed});
            }
        }
        Kind::Models=>{
            for e in models::inspect_cache(&raw.bytes,raw.hash).map_err(|_|Failure::Invalid)?{
                catalog_capture::check(cancel)?;
                rows.push(Row::Model{id:label(&e.key.model),version:label(&e.key.version),variant:label(&e.key.variant),publisher:label(&e.publisher),
                    license:label(&e.license),architecture:label(&e.architecture),quantization:label(&e.quantization),bytes:e.bytes,context:e.context,
                    parameters:e.parameters,vision:e.vision,tools:e.tools});
            }
        }
        Kind::ModelMarks=>return Err(Failure::Invalid),
    }
    Ok(Snapshot{kind,generation:raw.generation,fetched:raw.fetched_ms,expires:raw.expires_ms,observed:now,rows,present:true})
}
pub(crate) fn run(config:Config,p:Panel,cancel:&AtomicBool)->Result<Snapshot,Failure>{
    catalog_capture::check(cancel)?;
    let kind=match p{Panel::Studio=>Kind::Connectors,Panel::Models=>Kind::Models,_=>return Err(Failure::Invalid)};
    let rt=tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|_|Failure::Io)?;
    let raw=rt.block_on(review_marketplace_cache(&config.file,config.owner,kind)).map_err(error)?;
    let now=u64::try_from(SystemTime::now().duration_since(UNIX_EPOCH).map_err(|_|Failure::Invalid)?.as_millis()).map_err(|_|Failure::Limit)?;
    decode(kind,raw,now,cancel)
}
fn tr(l:Locale,en:&'static str,es:&'static str)->&'static str{match l{Locale::En=>en,Locale::Es=>es}}
fn optional(l:Locale,n:Option<u64>)->String{n.map_or_else(||tr(l,"unknown","desconocido").into(),|n|n.to_string())}
fn capability(l:Locale,c:models::Capability)->&'static str{match c{
    models::Capability::Unknown=>tr(l,"unknown","desconocido"),models::Capability::ClaimedYes=>tr(l,"claimed yes","sí declarado"),models::Capability::ClaimedNo=>tr(l,"claimed no","no declarado"),
}}
impl Snapshot{
    fn count(&self,filter:u8)->usize{self.rows.iter().filter(|r|r.includes(filter)).count()}
    pub(crate) fn previous(&self,filter:u8,start:usize)->Option<usize>{start.checked_sub(PAGE).filter(|n|*n<self.count(filter))}
    pub(crate) fn next(&self,filter:u8,start:usize)->Option<usize>{start.checked_add(PAGE).filter(|n|*n<self.count(filter))}
    pub(crate) fn lines(&self,l:Locale,filter:u8,start:usize)->Vec<String>{
        let mut lines=vec![match self.kind{Kind::Connectors=>tr(l,"Saved connector catalog","Catálogo guardado de conectores"),_=>tr(l,"Saved model catalog","Catálogo guardado de modelos")}.into()];
        if !self.present{lines.push(tr(l,"No saved catalog of this kind","No hay catálogo guardado de este tipo").into());return lines;}
        lines.push(format!("{}: {} · {}: {} ms · {}: {} ms",tr(l,"Cache generation","Generación de caché"),self.generation,tr(l,"Fetched","Obtenido"),self.fetched,tr(l,"Expires","Caduca"),self.expires));
        lines.push(if self.observed>=self.expires{tr(l,"Expired at read time","Caducado al leer")}else{tr(l,"Not expired at read time; not a trust decision","No caducado al leer; no es decisión de confianza")}.into());
        let count=self.count(filter);
        lines.push(format!("{}: {}–{} / {count}",tr(l,"Filtered page","Página filtrada"),if count==0{0}else{start+1},start.saturating_add(PAGE).min(count)));
        for row in self.rows.iter().filter(|r|r.includes(filter)).skip(start).take(PAGE){
            match row{
                Row::Connector{id,version,publisher,license,origin,channel,risk,capabilities,seed}=>{
                    lines.push(format!("{id} / {version} · {publisher} · {license}"));
                    let risk=match risk{connectors::Risk::ReadOnly=>tr(l,"read-only declared","solo lectura declarada"),connectors::Risk::MayWrite=>tr(l,"may write","puede escribir"),connectors::Risk::Destructive=>tr(l,"destructive","destructivo"),connectors::Risk::Unknown=>tr(l,"unknown","desconocido")};
                    lines.push(format!("{origin:?} · {channel:?} · {risk} · {}: {capabilities}",tr(l,"Declared capabilities","Capacidades declaradas")));
                    if let Some(p)=seed{
                        lines.push(format!("{}: {}",tr(l,"Documented setup","Configuración documentada"),p.setup));
                        if let Some(b)=p.native_setup_blocker{lines.push(format!("{}: {b}",tr(l,"Setup blocker","Bloqueo de configuración")));}
                    }
                }
                Row::Model{id,version,variant,publisher,license,architecture,quantization,bytes,context,parameters,vision,tools}=>{
                    lines.push(format!("{id} / {version} / {variant} · {publisher} · {license}"));
                    lines.push(format!("{architecture} · {quantization} · {bytes} B · {}: {} · {}: {}",tr(l,"Declared context","Contexto declarado"),optional(l,*context),tr(l,"Parameters","Parámetros"),optional(l,*parameters)));
                    lines.push(format!("{}: {} · {}: {}",tr(l,"Vision","Visión"),capability(l,*vision),tr(l,"Tools","Herramientas"),capability(l,*tools)));
                }
            }
        }
        if count==0{lines.push(tr(l,"No matching entries","No hay entradas coincidentes").into());}
        lines.push(tr(l,"Operator-selected cache namespace only. No F01 identity binding, verified publisher, installed state, local availability, download, connection or effective permission.",
            "Solo ámbito de caché seleccionado por el operador. Sin vínculo de identidad F01, publicador verificado, instalación, disponibilidad local, descarga, conexión ni permiso efectivo.").into());
        lines
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn exact_seed_filter_and_expired_metadata()->io::Result<()>{
        use sha2::{Digest,Sha256};
        let e=connectors::initial::draft("vercel").map_err(|_|io::Error::other("seed"))?;
        let bytes=connectors::encode(vec![e]).map_err(|_|io::Error::other("encode"))?;
        let hash=Sha256::digest(&bytes).into();
        let raw=CacheSnapshot{generation:1,fetched_ms:1,expires_ms:2,hash,bytes};
        let snap=decode(Kind::Connectors,Some(raw),2,&AtomicBool::new(false)).map_err(|_|io::Error::other("decode"))?;
        assert_eq!(snap.count(0),1);assert_eq!(snap.count(1),1);assert_eq!(snap.count(2),0);
        assert!(snap.next(0,0).is_none());
        let lines=snap.lines(Locale::En,0,0).join(" ");
        assert!(lines.contains("Expired at read time"));assert!(lines.contains("Setup blocker"));
        Ok(())
    }
    #[test]fn no_cache_or_wrong_panel_does_not_infer_installation()->io::Result<()>{
        let dir=tempfile::tempdir()?;
        let (_,Some(config))=split_startup_args(vec!["fixtures".into(),"--marketplace-cache".into(),dir.path().join("cache").into_os_string(),"a".repeat(64).into()])?else{panic!("missing config")};
        let cancel=AtomicBool::new(false);
        assert!(matches!(run(config.clone(),Panel::Chat,&cancel),Err(Failure::Invalid)));
        assert!(matches!(run(config,Panel::Studio,&AtomicBool::new(true)),Err(Failure::Cancelled)));
        assert!(std::fs::read_dir(dir.path())?.next().is_none());Ok(())
    }
}
