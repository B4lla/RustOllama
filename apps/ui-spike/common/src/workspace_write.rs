//! Explicit F04 laboratory mutation, never a product permission or atomic CAS.
//! The caller owns a confirmed, single-use plan derived from an accepted draft.
use ai_workspace::{Workspace, Error, EditResult, MAX_FILE, digest};
use crate::{Locale, workspace_view::Preview};
use std::sync::atomic::AtomicBool;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Receipt {
    pub(crate) path:String, pub(crate) before:String, pub(crate) after:String, pub(crate) checkpoint:String,
}
impl Receipt {
    fn valid(&self)->bool {
        hash(&self.before)&&hash(&self.after)&&hash(&self.checkpoint)&&self.before!=self.after
    }
}
fn hash(value:&str)->bool{
    value.len()==64&&value.bytes().all(|b|b.is_ascii_digit()||matches!(b,b'a'..=b'f'))
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Plan {
    Save { path:String, before:String, after:String, text:String },
    Rollback(Receipt),
}
impl Plan {
    pub(crate) fn path(&self)->&str{match self{Self::Save{path,..}=>path,Self::Rollback(r)=>&r.path}}
    pub(crate) fn before(&self)->&str{match self{Self::Save{before,..}=>before,Self::Rollback(r)=>&r.after}}
    pub(crate) fn after(&self)->&str{match self{Self::Save{after,..}=>after,Self::Rollback(r)=>&r.before}}
    pub(crate) fn rollback(&self)->bool{matches!(self,Self::Rollback(_))}
    fn valid(&self)->bool{
        !self.path().is_empty()&&hash(self.before())&&hash(self.after())&&self.before()!=self.after()
            && match self{
                Self::Save{text,after,..}=>crate::editor::supported(text)&&digest(text.as_bytes())==*after,
                Self::Rollback(receipt)=>receipt.valid(),
            }
    }
    pub(crate) fn lines(&self,locale:Locale)->Vec<String>{
        vec![
            tr(locale,if self.rollback(){"Review rollback of the last verified checkpoint"}else{"Review writing the complete draft to disk"},
                if self.rollback(){"Revisar reversión del último checkpoint verificado"}else{"Revisar escritura del borrador completo a disco"}).into(),
            format!("{}: {}",tr(locale,"Target","Destino"),crate::git_capture::escaped(self.path().as_bytes(),1024)),
            format!("{}: {}",tr(locale,"Expected SHA-256","SHA-256 esperado"),self.before()),
            format!("{}: {}",tr(locale,"Result SHA-256","SHA-256 resultante"),self.after()),
            tr(locale,"Only confirm for a trusted quiescent tree. A confirmed mutation cannot be cancelled. F04 is not atomic CAS against external writers.",
                "Confirma solo en un árbol de confianza sin escritores concurrentes. Una mutación confirmada no se puede cancelar. F04 no es CAS atómico frente a escritores externos.").into(),
        ]
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Rejection { Invalid, Conflict, Unavailable }
pub(crate) enum Outcome {
    Verified { receipt:Receipt, preview:Preview },
    Rejected(Rejection),
    Uncertain { checkpoint:Option<String> },
}
impl Outcome {
    pub(crate) fn rejected_before_dispatch()->Self{Self::Rejected(Rejection::Unavailable)}
}
#[derive(Debug,Default,PartialEq,Eq)]
pub(crate) enum Status {
    #[default] Idle,
    Verified(Receipt),
    Rejected(Rejection),
    Uncertain(Option<String>),
}
impl Status {
    pub(crate) fn uncertain(&self)->bool{matches!(self,Self::Uncertain(_))}
    pub(crate) fn lines(&self,locale:Locale)->Vec<String>{
        match self{
            Self::Idle=>Vec::new(),
            Self::Verified(r)=>vec![format!("{} · {}",tr(locale,"Verified write receipt","Recibo de escritura verificada"),r.checkpoint),
                format!("{}: {} · {}: {}",tr(locale,"Before","Antes"),r.before,tr(locale,"After","Después"),r.after)],
            Self::Rejected(Rejection::Conflict)=>vec![tr(locale,"Rejected: baseline changed. Draft retained; inspect and reconcile before retry.",
                "Rechazado: cambió el origen. Borrador conservado; inspecciona y reconcilia antes de reintentar.").into()],
            Self::Rejected(_)=>vec![tr(locale,"Rejected before mutation or by the F04 hash guard. Draft retained.",
                "Rechazado antes de mutar o por la guarda de hash F04. Borrador conservado.").into()],
            Self::Uncertain(id)=>{
                let mut lines=vec![tr(locale,"Mutation outcome uncertain. No retry or rollback from this draft. Inspect disk and preserve the draft before discarding it.",
                    "Resultado de mutación incierto. Sin reintento ni rollback desde este borrador. Inspecciona el disco y conserva el borrador antes de descartarlo.").into()];
                if let Some(id)=id{lines.push(format!("{}: {id}",tr(locale,"Reported checkpoint (not verified)","Checkpoint informado (no verificado)")));}
                lines
            }
        }
    }
}
fn tr(locale:Locale,en:&'static str,es:&'static str)->&'static str{match locale{Locale::En=>en,Locale::Es=>es}}

pub(crate) fn execute(workspace:&Workspace,plan:Plan)->Outcome{
    if !plan.valid(){return Outcome::Rejected(Rejection::Invalid);}
    // Preflight under the same cooperative lock. Still not atomic against
    // external processes that ignore this lock.
    let Ok(current)=workspace.read(plan.path(),0,MAX_FILE)else{return Outcome::Rejected(Rejection::Unavailable);};
    if current.sha256!=plan.before(){return Outcome::Rejected(Rejection::Conflict);}
    let result=match &plan{
        Plan::Save{path,before,text,..}=>workspace.replace(path,before,text.as_bytes()),
        Plan::Rollback(receipt)=>workspace.rollback(&receipt.checkpoint),
    };
    let EditResult{before,after,checkpoint}=match result{
        Ok(result)=>result,
        Err(Error::Conflict)=>return Outcome::Rejected(Rejection::Conflict),
        // A failure can occur after rename or checkpoint publication. Never
        // claim the file was unchanged or silently retry after entering F04.
        Err(_)=>return Outcome::Uncertain{checkpoint:None},
    };
    let receipt=Receipt{path:plan.path().to_owned(),before,after,checkpoint};
    let checkpoint=hash(&receipt.checkpoint).then(||receipt.checkpoint.clone());
    if !receipt.valid()||receipt.before!=plan.before()||receipt.after!=plan.after(){
        return Outcome::Uncertain{checkpoint};
    }
    let Ok(observed)=workspace.read(plan.path(),0,MAX_FILE)else{return Outcome::Uncertain{checkpoint};};
    if observed.sha256!=receipt.after||digest(observed.text.as_bytes())!=receipt.after{
        return Outcome::Uncertain{checkpoint};
    }
    let Ok(preview)=Preview::build(observed,&AtomicBool::new(false))else{return Outcome::Uncertain{checkpoint};};
    Outcome::Verified{receipt,preview}
}

#[cfg(test)]
mod tests{
    use super::*;
    fn setup()->std::io::Result<(tempfile::TempDir,std::path::PathBuf,std::path::PathBuf)>{
        let t=tempfile::tempdir()?;let root=t.path().join("source");let control=t.path().join("control");
        std::fs::create_dir(&root)?;std::fs::create_dir(&control)?;std::fs::write(root.join("a"),"before")?;
        Ok((t,root,control))
    }
    fn save()->Plan{Plan::Save{path:"a".into(),before:digest(b"before"),after:digest(b"after"),text:"after".into()}}
    #[test]
    fn exact_save_and_reverse_checkpoint()->Result<(),Box<dyn std::error::Error>>{
        let (_t,root,control)=setup()?;let workspace=Workspace::open(&root,&control)?;
        let Outcome::Verified{receipt,preview}=execute(&workspace,save())else{return Err("save not verified".into());};
        assert_eq!(preview.file.text,"after");assert!(control.join(format!("{}.json",receipt.checkpoint)).is_file());
        let Outcome::Verified{receipt:reverse,preview}=execute(&workspace,Plan::Rollback(receipt))else{return Err("rollback not verified".into());};
        assert_eq!(preview.file.text,"before");assert_eq!(reverse.after,digest(b"before"));
        assert_eq!(std::fs::read_to_string(root.join("a"))?,"before");Ok(())
    }
    #[test]
    fn stale_baseline_and_invalid_plan_do_not_write()->Result<(),Box<dyn std::error::Error>>{
        let (_t,root,control)=setup()?;let workspace=Workspace::open(&root,&control)?;
        std::fs::write(root.join("a"),"external")?;
        assert!(matches!(execute(&workspace,save()),Outcome::Rejected(Rejection::Conflict)));
        let invalid=Plan::Save{path:"a".into(),before:digest(b"external"),after:digest(b"wrong"),text:"other".into()};
        assert!(matches!(execute(&workspace,invalid),Outcome::Rejected(Rejection::Invalid)));
        assert_eq!(std::fs::read_to_string(root.join("a"))?,"external");Ok(())
    }
    #[test]
    fn rollback_refuses_later_external_write()->Result<(),Box<dyn std::error::Error>>{
        let (_t,root,control)=setup()?;let workspace=Workspace::open(&root,&control)?;
        let Outcome::Verified{receipt,..}=execute(&workspace,save())else{return Err("save not verified".into());};
        std::fs::write(root.join("a"),"external")?;
        assert!(matches!(execute(&workspace,Plan::Rollback(receipt)),Outcome::Rejected(Rejection::Conflict)));
        assert_eq!(std::fs::read_to_string(root.join("a"))?,"external");Ok(())
    }
}
