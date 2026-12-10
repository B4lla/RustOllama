//! Single in-memory workspace draft, separate from fixture tabs and source writes.
//! The baseline is the captured hash, not an authorization or live filesystem claim.
use crate::{Key, Locale, Selection, EditCommand, editor::{self, Buffer, Loaded},
    git_capture::escaped, unicode, workspace_view::Preview};
use ai_workspace::{digest, FileView};
use std::sync::atomic::AtomicBool;

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum External { Unknown, Matches, Changed(String), Unavailable }
pub(crate) struct Draft {
    buffer:Buffer,
    selection:Selection,
    pub(crate) baseline_hash:String,
    pub(crate) preview:Preview,
    pub(crate) show_original:bool,
    pub(crate) discard_review:bool,
    pub(crate) external:External,
    rejected:bool,
}
fn tr(locale:Locale,en:&'static str,es:&'static str)->&'static str {
    match locale{Locale::En=>en,Locale::Es=>es}
}
fn preview(buffer:&Buffer)->Option<Preview>{
    let text=buffer.text();
    Preview::build(FileView{sha256:digest(text.as_bytes()),total_bytes:text.len(),offset:0,text:text.to_owned()},
        &AtomicBool::new(false)).ok()
}
impl Draft {
    pub(crate) fn eligible(original:&Preview)->bool{
        original.file.total_bytes<=editor::MAX_BUFFER_BYTES && editor::supported(&original.file.text)
    }
    pub(crate) fn new(original:&Preview)->Option<Self>{
        if digest(original.file.text.as_bytes())!=original.file.sha256{return None;}
        let Loaded::Text(text)=editor::classify(original.file.text.as_bytes().to_vec())else{return None;};
        let buffer=Buffer::new(text);
        let preview=preview(&buffer)?;
        Some(Self{buffer,selection:Selection::default(),baseline_hash:original.file.sha256.clone(),
            preview,show_original:false,discard_review:false,external:External::Unknown,rejected:false})
    }
    pub(crate) fn rebased(base:&Preview,text:&str)->Option<Self>{
        let mut next=Self::new(base)?;
        let len=next.buffer.text().len();
        if next.buffer.replace(0..len,text).is_err(){return None;}
        if !next.refresh(){return None;}
        Some(next)
    }
    pub(crate) fn dirty(&self)->bool{self.buffer.dirty()}
    pub(crate) fn head(&self)->usize{self.selection.head}
    pub(crate) fn selected_text(&self)->Option<String>{
        let range=self.selection.range();
        if range.is_empty(){return None;}
        self.buffer.text().get(range).map(str::to_owned)
    }
    pub(crate) fn input_caption(&self)->String{
        let text=self.buffer.text();
        let at=self.selection.head;
        // Byte escaping is deliberately inert; the actual buffer remains UTF-8.
        let left=at.saturating_sub(80);let right=at.saturating_add(80).min(text.len());
        format!("{}{} │ {}{} · {}: {} · {} bytes",
            if left>0{"… "}else{""},escaped(&text.as_bytes()[left..at],80),
            escaped(&text.as_bytes()[at..right],80),if right<text.len(){" …"}else{""},
            "L",self.buffer.line_number(at),self.selection.range().len())
    }
    fn refresh(&mut self)->bool{
        // All Buffer mutations already enforce the 64 KiB, UTF-8 and line limits.
        // Preview additionally caps its rows, without rejecting valid text.
        let Some(next)=preview(&self.buffer)else{self.rejected=true;return false;};
        self.preview=next;self.rejected=false;true
    }
    pub(crate) fn can_history(&self,undo:bool)->bool{
        self.buffer.can(if undo{EditCommand::Undo}else{EditCommand::Redo})
    }
    pub(crate) fn history(&mut self,undo:bool)->bool{
        let command=if undo{EditCommand::Undo}else{EditCommand::Redo};
        if self.buffer.edit(command)!=Ok(true){return false;}
        self.selection=Selection::collapsed(0);
        self.refresh()
    }
    fn replace(&mut self,range:std::ops::Range<usize>,value:&str)->bool{
        let at=range.start.saturating_add(value.len());
        match self.buffer.replace(range,value){
            Ok(true)=>{
                let text=self.buffer.text();
                self.selection=Selection::collapsed(unicode::ceil(text,at));
                self.refresh()
            }
            Ok(false)=>false,
            Err(_)=>{self.rejected=true;true}
        }
    }
    pub(crate) fn key(&mut self,key:Key<'_>)->bool{
        let text=self.buffer.text();
        if !self.selection.valid(text){return false;}
        let old=self.selection;
        match key{
            Key::Insert(value)|Key::Paste(value)=>return self.replace(old.range(),value),
            Key::Enter=>{
                // Preserve CRLF for a consistently CRLF baseline, otherwise insert LF.
                let base=self.buffer.original().as_bytes();
                let crlf=base.contains(&b'\n')&&base.iter().enumerate().all(|(i,b)|*b!=b'\n'||i>0&&base[i-1]==b'\r');
                return self.replace(old.range(),if crlf{"\r\n"}else{"\n"});
            }
            Key::Backspace|Key::Delete=>{let range=old.deletion(text,key==Key::Backspace);return self.replace(range,"");}
            Key::DeleteWordBackward|Key::DeleteWordForward=>{
                let range=old.word_deletion(text,key==Key::DeleteWordBackward);return self.replace(range,"");
            }
            Key::Cut if !old.range().is_empty()=>return self.replace(old.range(),""),
            Key::Undo=>return self.history(true),
            Key::Redo=>return self.history(false),
            Key::SelectAll=>self.selection=Selection{anchor:0,head:text.len()},
            Key::Move(motion,extend)=>self.selection=old.moved(text,motion,extend),
            _=>return false,
        }
        if self.selection!=old {self.rejected=false;true}else{false}
    }
    pub(crate) fn summary(&self,locale:Locale)->Vec<String>{
        let mut lines=vec![tr(locale,"Memory-only draft · edits do not write to disk",
            "Borrador en memoria · editar no escribe en disco").into(),
            format!("{} · {}: {}",if self.show_original{tr(locale,"Captured original","Original capturado")}
                else{tr(locale,"Draft","Borrador")},tr(locale,"State","Estado"),
                if self.dirty(){tr(locale,"Modified","Modificado")}else{tr(locale,"Unmodified","Sin cambios")}),
            format!("{}: {}",tr(locale,"Baseline SHA-256","SHA-256 de origen"),self.baseline_hash),
            format!("{}: {} · {} bytes",tr(locale,"Draft SHA-256","SHA-256 del borrador"),self.preview.file.sha256,self.preview.file.total_bytes)];
        lines.push(match &self.external{
            External::Unknown=>tr(locale,"External state not checked","Estado externo sin comprobar").into(),
            External::Matches=>tr(locale,"Last read matched baseline; not a current guarantee","Última lectura coincidió con el origen; no garantiza el estado actual").into(),
            External::Changed(hash)=>format!("{} · SHA-256 {hash}",tr(locale,"External content differs; draft retained","El contenido externo difiere; borrador conservado")),
            External::Unavailable=>tr(locale,"External check unavailable; draft retained","Comprobación externa no disponible; borrador conservado").into(),
        });
        if self.dirty(){
            let (range,replacement)=editor::changed_span(self.buffer.original(),self.buffer.text());
            lines.push(format!("{} {}..{} · -{} / +{} bytes",
                tr(locale,"Conservative changed byte span","Intervalo conservador de bytes modificados"),
                range.start,range.end,range.len(),replacement.len()));
            lines.push(format!("{}: {}",tr(locale,"Before","Antes"),escaped(self.buffer.original()[range].as_bytes(),160)));
            lines.push(format!("{}: {}",tr(locale,"After","Después"),escaped(replacement.as_bytes(),160)));
        }
        if self.rejected{lines.push(tr(locale,"Edit rejected by bounded editor","Edición rechazada por los límites del editor").into());}
        if self.discard_review{lines.push(tr(locale,"Confirm discarding this memory-only draft; discarding does not write to disk.",
            "Confirma descartar el borrador en memoria; el descarte no escribe en disco.").into());}
        lines
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    use crate::{Motion,workspace_view::Failure};
    fn original(text:&str)->Result<Preview,Failure>{
        Preview::build(FileView{sha256:digest(text.as_bytes()),total_bytes:text.len(),offset:0,text:text.into()},&AtomicBool::new(false))
    }
    #[test]
    fn bounded_buffer_edit_undo_redo_and_baseline(){
        let Ok(p)=original("a\r\nb\r\n")else{panic!("preview");};
        let Some(mut d)=Draft::new(&p)else{panic!("draft");};
        assert!(d.key(Key::Insert("x")));
        assert!(d.key(Key::Enter));
        assert_eq!(d.buffer.text(),"x\r\na\r\nb\r\n");
        assert!(d.dirty());
        assert_eq!(d.baseline_hash,p.file.sha256);
        assert!(d.history(true));assert!(d.history(true));assert!(!d.dirty());
        assert!(d.history(false));assert!(d.dirty());
        assert!(d.summary(Locale::Es).join(" ").contains("Intervalo conservador"));
    }
    #[test]
    fn unicode_deletion_and_exact_selection(){
        let Ok(p)=original("e\u{301}👩‍💻z")else{panic!("preview");};
        let Some(mut d)=Draft::new(&p)else{panic!("draft");};
        assert!(d.key(Key::Delete));assert_eq!(d.buffer.text(),"👩‍💻z");
        assert!(d.key(Key::Move(Motion::Right,true)));
        assert_eq!(d.selected_text().as_deref(),Some("👩‍💻"));
        assert!(d.key(Key::Cut));assert_eq!(d.buffer.text(),"z");
    }
    #[test]
    fn invalid_or_oversized_edit_retains_previous_content(){
        let Ok(p)=original("abc")else{panic!("preview");};
        let Some(mut d)=Draft::new(&p)else{panic!("draft");};
        assert!(d.key(Key::Paste(&"a".repeat(editor::MAX_BUFFER_BYTES+1))));
        assert_eq!(d.buffer.text(),"abc");assert!(!d.dirty());assert!(d.rejected);
        assert!(d.key(Key::Paste("\0")));assert_eq!(d.buffer.text(),"abc");
    }
}
