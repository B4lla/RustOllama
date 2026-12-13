//! Explicit review of an existing checkpoint, with an independent digest,
//! revision and canonical F01 conversation scope. No restore or compaction.
use crate::{Locale,catalog_capture::{self,Failure}};
use ai_context_engine::{Scope,selection::checkpoint::{Head,Record,CheckpointReview,MAX_CHECKPOINT_BYTES,review_checkpoint}};
use ai_domain::ConversationId;
use ai_persistence::{OfflineProjectReview,StoreError};
use std::{ffi::OsString,io,path::PathBuf,sync::atomic::AtomicBool};
const PAGE:usize=8;
#[derive(Clone)]
pub(crate) struct Config{data:PathBuf,chat:ConversationId,file:PathBuf,head:Head}
fn digest(s:&str)->Option<[u8;32]>{
    if s.len()!=64||!s.bytes().all(|b|b.is_ascii_digit()||matches!(b,b'a'..=b'f')){return None;}
    let mut hash=[0;32];for(i,b)in hash.iter_mut().enumerate(){*b=u8::from_str_radix(&s[i*2..i*2+2],16).ok()?;}
    (hash!=[0;32]).then_some(hash)
}
pub(crate) fn split_startup_args(mut args:Vec<OsString>)->io::Result<(Vec<OsString>,Option<Config>)>{
    let positions:Vec<_>=args.iter().enumerate().filter_map(|(i,a)|(a=="--context-checkpoint").then_some(i)).collect();
    if positions.is_empty(){return Ok((args,None));}
    let invalid=||io::Error::new(io::ErrorKind::InvalidInput,"--context-checkpoint requires absolute data and checkpoint paths, chat, revision and SHA-256");
    let i=positions[0];
    if positions.len()!=1||i==0||i.checked_add(6)!=Some(args.len()){return Err(invalid());}
    let tail=args.split_off(i);
    let [_,data,chat,file,revision,hash]=tail.as_slice()else{return Err(invalid());};
    let data=PathBuf::from(data);let file=PathBuf::from(file);
    if !data.is_absolute()||!file.is_absolute()||file.file_name().is_none(){return Err(invalid());}
    let chat=ConversationId::parse(chat.to_str().ok_or_else(invalid)?).map_err(|_|invalid())?;
    let revision=revision.to_str().filter(|s|!s.is_empty()&&s.len()<=19&&s.bytes().all(|b|b.is_ascii_digit())).and_then(|s|s.parse::<u64>().ok()).filter(|n|*n>0&&*n<=i64::MAX as u64).ok_or_else(invalid)?;
    let hash=digest(hash.to_str().ok_or_else(invalid)?).ok_or_else(invalid)?;
    Ok((args,Some(Config{data,chat,file,head:Head{revision,digest:hash}})))
}
fn error(e:StoreError)->Failure{match e{StoreError::Busy=>Failure::Busy,StoreError::UnsafePath=>Failure::UnsafeFile,StoreError::Io(_)|StoreError::Sql(_)|StoreError::MissingDatabase=>Failure::Io,_=>Failure::Invalid}}
pub(crate) struct Snapshot{chat:ConversationId,review:CheckpointReview}
pub(crate) fn run(config:Config,cancel:&AtomicBool)->Result<Snapshot,Failure>{
    catalog_capture::check(cancel)?;
    let data=ai_ipc::linux::checked_directory(&config.data).map_err(|_|Failure::UnsafeFile)?;
    let parent=ai_ipc::linux::checked_directory(config.file.parent().ok_or(Failure::UnsafeFile)?).map_err(|_|Failure::UnsafeFile)?;
    let file=parent.join(config.file.file_name().ok_or(Failure::UnsafeFile)?);
    let rt=tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|_|Failure::Io)?;
    let review=rt.block_on(async{
        let lease=OfflineProjectReview::open_conversation(&data,&config.chat).await.map_err(error)?;
        let observed=(||{
            let scope=lease.scope();
            let scope=Scope{owner:scope.owner.clone(),workspace:scope.workspace.clone(),project:scope.project.clone(),conversation:scope.conversation.clone().ok_or(Failure::Invalid)?};
            let raw=catalog_capture::read_bytes(&file,MAX_CHECKPOINT_BYTES,cancel)?;
            catalog_capture::check(cancel)?;
            let record=Record::from_parts(config.head,raw);
            review_checkpoint(&record,&scope).map_err(|_|Failure::Invalid)
        })();
        lease.finish().await.map_err(error)?;
        observed
    })?;
    catalog_capture::check(cancel)?;
    Ok(Snapshot{chat:config.chat,review})
}
fn tr(l:Locale,en:&'static str,es:&'static str)->&'static str{match l{Locale::En=>en,Locale::Es=>es}}
fn label(value:&str)->String{
    let mut out=String::new();
    for c in value.chars(){let s=c.escape_default().to_string();if out.len()+s.len()>96{out.push('…');break;}out.push_str(&s);}out
}
fn optional(l:Locale,n:Option<u64>)->String{n.map_or_else(||tr(l,"unknown","desconocido").into(),|n|n.to_string())}
impl Snapshot{
    fn count(&self,events:bool)->usize{if events{self.review.events.len()}else{self.review.items.len()}}
    pub(crate) fn previous(&self,events:bool,start:usize)->Option<usize>{start.checked_sub(PAGE).filter(|n|*n<self.count(events))}
    pub(crate) fn next(&self,events:bool,start:usize)->Option<usize>{start.checked_add(PAGE).filter(|n|*n<self.count(events))}
    pub(crate) fn lines(&self,l:Locale,events:bool,start:usize)->Vec<String>{
        let p=&self.review.panel;let v=&p.view;
        let mut rows=vec![
            format!("{}: {} · {}: {}",tr(l,"Conversation","Conversación"),self.chat.as_str(),tr(l,"Saved revision","Revisión guardada"),v.revision),
            format!("{}: {} · {}: {} · {}: {}",tr(l,"Saved context window","Ventana guardada"),v.budget.window,tr(l,"Output reserve","Reserva de salida"),v.budget.output_reserve,tr(l,"Safety margin","Margen de seguridad"),v.budget.margin),
            format!("{}: {} · {}: {}",tr(l,"Input budget","Presupuesto de entrada"),optional(l,v.budget.input_limit().ok()),tr(l,"Current measured tokens","Tokens medidos actuales"),optional(l,None)),
            format!("{}: {} · {}: {} · {}: {}",tr(l,"Archived items","Elementos archivados"),v.archived_count,tr(l,"Recorded events","Eventos registrados"),p.event_count,
                tr(l,"Historical undo recorded","Deshacer histórico registrado"),if p.can_undo{tr(l,"yes","sí")}else{tr(l,"no","no")}),
        ];
        for (c,n) in &p.categories{rows.push(format!("{c:?} · {}: {} · {}: {} · {}: {} · {}: {}",tr(l,"Active","Activos"),n.active,tr(l,"Archived","Archivados"),n.archived,tr(l,"Pinned","Fijados"),n.pinned,tr(l,"Stale in checkpoint","Obsoletos en checkpoint"),n.stale));}
        let total=self.count(events);
        rows.push(format!("{}: {}–{} / {total}",if events{tr(l,"Event page","Página de eventos")}else{tr(l,"Item page","Página de elementos")},if total==0{0}else{start+1},start.saturating_add(PAGE).min(total)));
        if events{
            for (i,e) in self.review.events.iter().enumerate().skip(start).take(PAGE){
                rows.push(format!("#{} · {} · {} → {} tokens · {}: {} · {}: {}",i+1,if e.undo{tr(l,"Undo","Deshacer")}else if e.summarized{tr(l,"Summary event","Evento de resumen")}else{tr(l,"Selection event","Evento de selección")},
                    optional(l,e.before_tokens),e.after_tokens,tr(l,"Excluded","Excluidos"),e.excluded,tr(l,"Restored","Restaurados"),e.restored));
            }
        }else{
            for item in self.review.items.iter().skip(start).take(PAGE){
                rows.push(format!("{} · {:?} · {} B · {}{}{}",label(&item.id),item.category,item.bytes,
                    if item.active{tr(l,"Active","Activo")}else{tr(l,"Archived","Archivado")},
                    if item.pinned{tr(l," · pinned"," · fijado")}else{""},if item.critical{tr(l," · critical"," · crítico")}else{""}));
            }
        }
        rows.push(tr(l,"Checkpoint digest and scope matched. Historical counts only; no current tokenizer receipt, live capacity, restore, undo or model grant.",
            "Digest y alcance del checkpoint coinciden. Solo recuentos históricos; sin recibo actual del tokenizador, capacidad en vivo, restauración, deshacer ni permiso de modelo.").into());
        rows
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn cancelled_and_invalid_head_are_passive()->io::Result<()>{
        let dir=tempfile::tempdir()?;
        let args=vec!["fixtures".into(),"--context-checkpoint".into(),dir.path().join("data").into_os_string(),"chat".into(),dir.path().join("record").into_os_string(),"1".into(),"a".repeat(64).into()];
        let (_,Some(config))=split_startup_args(args)?else{panic!("missing config")};
        assert!(matches!(run(config,&AtomicBool::new(true)),Err(Failure::Cancelled)));
        assert!(digest(&"0".repeat(64)).is_none());assert!(digest("bad").is_none());
        assert!(!label("a\n\u{202e}").contains('\n'));Ok(())
    }
}
