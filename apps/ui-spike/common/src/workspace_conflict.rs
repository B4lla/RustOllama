//! Bounded, explicitly reviewed, memory-only reconciliation of workspace text.
//! The accepted observation is not a live-file identity or a write grant.
use crate::{ConflictChoice, Locale, editor, workspace_view::{Preview, Failure}, git_capture::escaped};
use ai_workspace::{digest, FileView};
use std::sync::atomic::AtomicBool;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Extra { Observed, Recovery, Proposed }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Choice { External(ConflictChoice), Restore }
pub(crate) struct Review {
    pub(crate) choice:Choice,
    pub(crate) baseline:String,
    pub(crate) local:String,
    pub(crate) target:String,
    pub(crate) proposed:Preview,
}
pub(crate) fn snapshot(text:&str)->Result<Preview,Failure>{
    if !editor::supported(text){return Err(Failure::Unsupported);}
    Preview::build(FileView{sha256:digest(text.as_bytes()),total_bytes:text.len(),offset:0,text:text.to_owned()},
        &AtomicBool::new(false))
}
fn valid(p:&Preview)->bool{
    editor::supported(&p.file.text)&&p.file.total_bytes==p.file.text.len()&&p.file.offset==0
        &&digest(p.file.text.as_bytes())==p.file.sha256
}
impl Review {
    /// Target is the accepted external observation or the existing baseline.
    pub(crate) fn build(choice:Choice,base:&Preview,local:&Preview,target:&Preview,recovery:Option<&Preview>)->Option<Self>{
        if !valid(base)||!valid(local)||!valid(target){return None;}
        let text=match choice{
            Choice::External(ConflictChoice::KeepLocal)=>local.file.text.clone(),
            Choice::External(ConflictChoice::UseObserved)=>target.file.text.clone(),
            Choice::External(ConflictChoice::MergeDisjoint)=>editor::merge_disjoint(&base.file.text,&local.file.text,&target.file.text)?,
            Choice::Restore=>{
                let recovery=recovery.filter(|p|valid(p))?;
                if target.file.sha256!=base.file.sha256{return None;}
                recovery.file.text.clone()
            }
        };
        let proposed=snapshot(&text).ok()?;
        Some(Self{choice,baseline:base.file.sha256.clone(),local:local.file.sha256.clone(),
            target:target.file.sha256.clone(),proposed})
    }
    pub(crate) fn matches(&self,base:&Preview,local:&Preview,target:&Preview)->bool{
        self.baseline==base.file.sha256&&self.local==local.file.sha256&&self.target==target.file.sha256
    }
    pub(crate) fn lines(&self,locale:Locale,replaces_recovery:bool)->Vec<String>{
        let tr=|en:&'static str,es:&'static str|if locale==Locale::Es{es}else{en};
        let choice=match self.choice{
            Choice::External(ConflictChoice::KeepLocal)=>tr("Keep local text on observed base","Conservar local sobre base observada"),
            Choice::External(ConflictChoice::UseObserved)=>tr("Use observed text","Usar texto observado"),
            Choice::External(ConflictChoice::MergeDisjoint)=>tr("Merge disjoint changes","Combinar cambios separados"),
            Choice::Restore=>tr("Restore previous local copy as draft","Restaurar copia local anterior como borrador"),
        };
        let mut lines=vec![choice.into(),
            format!("{}: {}",tr("Previous base","Base anterior"),self.baseline),
            format!("{}: {}",tr("Current local","Local actual"),self.local),
            format!("{}: {}",tr("New base","Nueva base"),self.target),
            format!("{}: {} · {} bytes",tr("Proposed draft","Borrador propuesto"),self.proposed.file.sha256,self.proposed.file.total_bytes),
            tr("Confirmation only changes memory. Old edit history is reset; a later disk save needs a separate review.",
                "Confirmar solo modifica memoria. Se reinicia el historial anterior; guardar en disco exige otra revisión.").into()];
        if replaces_recovery{lines.push(tr("Confirmation replaces the single previous local recovery copy.",
            "Confirmar sustituye la única copia local anterior de recuperación.").into());}
        lines
    }
}
pub(crate) fn comparison(locale:Locale,base:&Preview,observed:&Preview)->Vec<String>{
    let tr=|en:&'static str,es:&'static str|if locale==Locale::Es{es}else{en};
    let (range,replacement)=editor::changed_span(&base.file.text,&observed.file.text);
    vec![format!("{} {}..{} · -{} / +{} bytes",tr("External changed span","Intervalo externo modificado"),
            range.start,range.end,range.len(),replacement.len()),
        format!("{}: {}",tr("External before","Externo antes"),escaped(base.file.text[range].as_bytes(),160)),
        format!("{}: {}",tr("External after","Externo después"),escaped(replacement.as_bytes(),160))]
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn disjoint_merge_is_exact_and_overlap_refused()->Result<(),Failure>{
        let base=snapshot("one\nmiddle\nlast\n")?;
        let local=snapshot("ONE\nmiddle\nlast\n")?;
        let external=snapshot("one\nmiddle\nLAST\n")?;
        let r=Review::build(Choice::External(ConflictChoice::MergeDisjoint),&base,&local,&external,None);
        assert!(r.is_some_and(|r|r.proposed.file.text=="ONE\nmiddle\nLAST\n"));
        let overlap=snapshot("another\nmiddle\nlast\n")?;
        assert!(Review::build(Choice::External(ConflictChoice::MergeDisjoint),&base,&local,&overlap,None).is_none());
        Ok(())
    }
    #[test]
    fn keep_use_restore_and_identity_are_distinct()->Result<(),Failure>{
        let base=snapshot("base")?;let local=snapshot("local")?;let external=snapshot("external")?;
        let keep=Review::build(Choice::External(ConflictChoice::KeepLocal),&base,&local,&external,None);
        assert!(keep.is_some_and(|r|r.proposed.file.text=="local"&&r.matches(&base,&local,&external)));
        let use_it=Review::build(Choice::External(ConflictChoice::UseObserved),&base,&local,&external,None);
        assert!(use_it.is_some_and(|r|r.proposed.file.text=="external"&&!r.matches(&base,&external,&local)));
        let restore=Review::build(Choice::Restore,&external,&external,&external,Some(&local));
        assert!(restore.is_some_and(|r|r.proposed.file.text=="local"&&r.target==external.file.sha256));
        Ok(())
    }
}
