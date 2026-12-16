//! Window-local notification inbox. Typed observations only; never raw provider
//! messages, filesystem paths, file contents, credentials or audit payloads.
use crate::{Action, ControlSpec, Locale, Palette, Panel, Text};
use std::collections::VecDeque;

const CAPACITY: usize = 32;
const PAGE: usize = 4;
const ROW_IDS: [&str; PAGE] = ["notice-read-0","notice-read-1","notice-read-2","notice-read-3"];

#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash)]
pub enum NotificationFilter { All, Unread, Attention }
#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash)]
pub enum NotificationCommand {
    Toggle, Filter(NotificationFilter), Previous, Next, Read(u64), ReadAll, ClearRead,
}
#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash)]
pub enum NotificationSeverity { Info, Warning, Error }
impl NotificationSeverity {
    pub fn foreground(self,p:Palette)->u32 {
        match self { Self::Info=>p.text,Self::Warning=>p.terminal_yellow,Self::Error=>p.danger }
    }
    fn label(self,l:Locale)->&'static str {
        l.text(match self { Self::Info=>Text::NoticeInfo,Self::Warning=>Text::NoticeWarning,Self::Error=>Text::NoticeError })
    }
}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub(crate) enum Kind {
    PageFailed, SplitFailed, EditorRejected, DirtyClose, TabLimit,
    WorkerFailed, WorkspaceReadFailed, WorkspaceExternalChanged,
    WorkspaceWriteVerified, WorkspaceWriteRejected, WorkspaceWriteUncertain,
    GitReadFailed, DiagnosticFailed, ServiceReviewFailed, ServiceMetadataChanged, Session(Text), WindowFailed,
}
impl Kind {
    fn severity(self)->NotificationSeverity {
        use NotificationSeverity::*;
        match self {
            Self::WorkspaceWriteVerified|Self::ServiceMetadataChanged|Self::Session(Text::SessionSaved)=>Info,
            Self::EditorRejected|Self::DirtyClose|Self::TabLimit|Self::WorkspaceExternalChanged|
            Self::WorkspaceWriteRejected|Self::Session(Text::SessionDirty|Text::SessionBusy|Text::SessionFull|
                Text::StudioCheckpointBlocked|Text::ComposeSessionBlocked|Text::WorkspaceSessionBlocked|Text::SessionPartial)=>Warning,
            _=>Error,
        }
    }
    fn label(self)->Text {
        match self {
            Self::PageFailed=>Text::NoticePageFailed,Self::SplitFailed=>Text::NoticeSplitFailed,
            Self::EditorRejected=>Text::EditRejected,Self::DirtyClose=>Text::DirtyClose,Self::TabLimit=>Text::TabLimit,
            Self::WorkerFailed=>Text::NoticeWorkerFailed,Self::WorkspaceReadFailed=>Text::NoticeWorkspaceReadFailed,
            Self::WorkspaceExternalChanged=>Text::NoticeWorkspaceExternalChanged,
            Self::WorkspaceWriteVerified=>Text::NoticeWriteVerified,Self::WorkspaceWriteRejected=>Text::NoticeWriteRejected,
            Self::WorkspaceWriteUncertain=>Text::NoticeWriteUncertain,Self::GitReadFailed=>Text::NoticeGitFailed,
            Self::DiagnosticFailed=>Text::NoticeDiagnosticFailed,Self::ServiceReviewFailed=>Text::NoticeServiceReviewFailed,
            Self::ServiceMetadataChanged=>Text::NoticeServiceMetadataChanged,Self::Session(t)=>t,Self::WindowFailed=>Text::WindowFailed,
        }
    }
}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
struct Entry { id:u64, panel:Panel, kind:Kind, repeats:u32, read:bool }
#[derive(Debug,Clone,PartialEq,Eq,Hash)]
pub struct NotificationRow {
    pub text:String, pub severity:NotificationSeverity, pub read:bool, pub control:ControlSpec,
}
pub(crate) struct Inbox {
    entries:VecDeque<Entry>, revision:u64, next_id:u64, dropped:u64,
    visible:bool, filter:NotificationFilter, start:usize,
}
impl Default for Inbox {
    fn default()->Self { Self{entries:VecDeque::new(),revision:0,next_id:0,dropped:0,
        visible:false,filter:NotificationFilter::All,start:0} }
}
impl Inbox {
    pub(crate) fn push(&mut self,panel:Panel,kind:Kind) {
        let (Some(revision),Some(id))=(self.revision.checked_add(1),self.next_id.checked_add(1)) else{return;};
        self.revision=revision;self.next_id=id;
        // A repeat is a new occurrence and invalidates earlier row controls.
        if let Some(last)=self.entries.front_mut().filter(|e|!e.read&&e.kind==kind&&e.panel==panel){
            last.id=id;last.repeats=last.repeats.saturating_add(1);
        }else{
            if self.entries.len()==CAPACITY {
                self.entries.pop_back();self.dropped=self.dropped.saturating_add(1);
            }
            self.entries.push_front(Entry{id,panel,kind,repeats:1,read:false});
        }
        self.start=0;
    }
    pub(crate) fn unread(&self)->usize { self.entries.iter().filter(|e|!e.read).count() }
    pub(crate) fn visible(&self)->bool { self.visible }
    fn matching(&self)->impl Iterator<Item=&Entry> {
        self.entries.iter().filter(|e|match self.filter {
            NotificationFilter::All=>true,NotificationFilter::Unread=>!e.read,
            NotificationFilter::Attention=>e.kind.severity()!=NotificationSeverity::Info,
        })
    }
    fn total(&self)->usize{self.matching().count()}
    fn last(&self)->usize{self.total().saturating_sub(1)/PAGE*PAGE}
    fn allowed(&self,c:NotificationCommand)->bool {
        use NotificationCommand::*;
        if self.revision==u64::MAX{return false;}
        if c==Toggle{return true;}
        if !self.visible{return false;}
        match c{
            Toggle=>true,Filter(f)=>self.filter!=f,Previous=>self.start>0,Next=>self.start<self.last(),
            Read(id)=>self.matching().skip(self.start).take(PAGE).any(|e|e.id==id&&!e.read),
            ReadAll=>self.unread()>0,ClearRead=>self.entries.iter().any(|e|e.read),
        }
    }
    fn action(&self,c:NotificationCommand)->Option<Action>{
        self.allowed(c).then_some(Action::Notifications{revision:self.revision,command:c})
    }
    pub(crate) fn apply(&mut self,revision:u64,c:NotificationCommand)->bool{
        if self.action(c)!=Some(Action::Notifications{revision,command:c}){return false;}
        use NotificationCommand::*;
        match c{
            Toggle=>self.visible=!self.visible,
            Filter(f)=>{self.filter=f;self.start=0;}
            Previous=>self.start=self.start.saturating_sub(PAGE),
            Next=>self.start+=PAGE,
            Read(id)=>{if let Some(e)=self.entries.iter_mut().find(|e|e.id==id){e.read=true;}else{return false;}}
            ReadAll=>self.entries.iter_mut().for_each(|e|e.read=true),
            ClearRead=>self.entries.retain(|e|!e.read),
        }
        self.start=self.start.min(self.last());
        self.revision+=1;true
    }
    pub(crate) fn summary(&self,l:Locale)->String {
        let unread=self.unread();
        if !self.visible{return format!("{} · {}",l.text(Text::NoticeTitle),unread);}
        format!("{} · {}: {} · {}: {} · {}: {}",l.text(Text::NoticeTitle),l.text(Text::NoticeUnread),unread,
            l.text(Text::NoticeRetained),self.entries.len(),l.text(Text::NoticeEvicted),self.dropped)
    }
    pub(crate) fn controls(&self)->Vec<ControlSpec>{
        use NotificationCommand::*;
        let spec=|id,label,c,selected|ControlSpec{id,label,action:self.action(c),selected};
        let mut out=vec![spec("notice-toggle",Text::NoticeTitle,Toggle,self.visible)];
        if self.visible {
            for (id,label,filter) in [("notice-all",Text::NoticeAll,NotificationFilter::All),
                ("notice-unread",Text::NoticeUnread,NotificationFilter::Unread),
                ("notice-attention",Text::NoticeAttention,NotificationFilter::Attention)] {
                out.push(spec(id,label,Filter(filter),self.filter==filter));
            }
            out.extend([spec("notice-prev",Text::Previous,Previous,false),spec("notice-next",Text::Next,Next,false),
                spec("notice-read-all",Text::NoticeReadAll,ReadAll,false),spec("notice-clear-read",Text::NoticeClearRead,ClearRead,false)]);
        }
        out
    }
    pub(crate) fn rows(&self,l:Locale)->Vec<NotificationRow>{
        if !self.visible{return Vec::new();}
        self.matching().skip(self.start).take(PAGE).enumerate().map(|(i,e)|{
            let severity=e.kind.severity();
            let text=format!("#{} · {} · {} · {}{}{}",e.id,severity.label(l),l.panel(e.panel),
                l.text(e.kind.label()),if e.read{" · ✓"}else{" · •"},
                if e.repeats>1{format!(" · ×{}",e.repeats)}else{String::new()});
            NotificationRow{text,severity,read:e.read,control:ControlSpec{id:ROW_IDS[i],label:Text::NoticeRead,
                action:self.action(NotificationCommand::Read(e.id)),selected:e.read}}
        }).collect()
    }
}

impl crate::Model {
    pub(crate) fn notify(&mut self,panel:Panel,kind:Kind){self.notifications.push(panel,kind);}
    pub(crate) fn set_notice(&mut self,notice:crate::Notice){
        self.notice=Some(notice);
        let kind=match notice{crate::Notice::DirtyClose=>Kind::DirtyClose,
            crate::Notice::TabLimit=>Kind::TabLimit,crate::Notice::EditRejected(_)=>Kind::EditorRejected};
        self.notify(self.display.panel,kind);
    }
    pub fn notification_summary(&self)->String{self.notifications.summary(self.locale())}
    pub fn notifications_visible(&self)->bool{self.notifications.visible()}
    pub fn notification_controls(&self)->Vec<ControlSpec>{self.notifications.controls()}
    pub fn notification_rows(&self)->Vec<NotificationRow>{self.notifications.rows(self.locale())}
    // Observe only genuine transitions into failed fixture pages. Never copy
    // raw error strings; rendering or switching locale cannot emit events.
    pub(crate) fn failed_pages(&self)->[Option<(Panel,usize)>;2]{
        let error=|d:&crate::Display|(!d.loading&&d.error.is_some()).then_some((d.panel,d.start));
        [error(&self.display),self.split_page.as_ref().and_then(error)]
    }
    pub(crate) fn observe_failed_pages(&mut self,before:[Option<(Panel,usize)>;2]){
        for (i,(old,new)) in before.into_iter().zip(self.failed_pages()).enumerate(){
            if old!=new{
                if let Some((panel,_))=new{self.notify(panel,if i==0{Kind::PageFailed}else{Kind::SplitFailed});}
            }
        }
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    fn action(q:&Inbox,c:NotificationCommand)->Action{q.action(c).expect("enabled")}
    fn apply(q:&mut Inbox,c:NotificationCommand)->bool{
        let Some(Action::Notifications{revision,command})=q.action(c)else{return false;};q.apply(revision,command)
    }
    #[test]
    fn repeat_is_unread_and_invalidates_old_row_action(){
        let mut q=Inbox::default();q.push(Panel::Source,Kind::EditorRejected);
        assert!(apply(&mut q,NotificationCommand::Toggle));
        let old=action(&q,NotificationCommand::Read(1));
        q.push(Panel::Source,Kind::EditorRejected);
        assert_eq!(q.unread(),1);assert_eq!(q.entries[0].repeats,2);
        let Action::Notifications{revision,command}=old else{panic!("action")};
        assert!(!q.apply(revision,command));assert!(apply(&mut q,NotificationCommand::Read(2)));
        q.push(Panel::Source,Kind::EditorRejected);assert_eq!(q.entries.len(),2);assert_eq!(q.unread(),1);
    }
    #[test]
    fn capacity_and_eviction_are_explicit(){
        let mut q=Inbox::default();
        for i in 0..40{q.push(Panel::Source,if i%2==0{Kind::EditorRejected}else{Kind::PageFailed});}
        assert_eq!(q.entries.len(),32);assert_eq!(q.dropped,8);assert_eq!(q.entries.front().map(|e|e.id),Some(40));
        assert_eq!(q.entries.back().map(|e|e.id),Some(9));
    }
    #[test]
    fn filters_and_paging_only_mark_visible_rows(){
        let mut q=Inbox::default();
        for i in 0..10{q.push(Panel::Source,if i%2==0{Kind::WorkspaceWriteVerified}else{Kind::PageFailed});}
        assert!(apply(&mut q,NotificationCommand::Toggle));
        assert!(apply(&mut q,NotificationCommand::Filter(NotificationFilter::Attention)));
        assert_eq!(q.total(),5);assert!(apply(&mut q,NotificationCommand::Next));
        assert!(q.action(NotificationCommand::Read(10)).is_none());
        assert!(apply(&mut q,NotificationCommand::Read(2)));
        assert_eq!(q.unread(),9);assert!(apply(&mut q,NotificationCommand::Filter(NotificationFilter::Unread)));
        assert_eq!(q.total(),9);assert!(apply(&mut q,NotificationCommand::ReadAll));assert_eq!(q.start,0);
        assert!(q.rows(Locale::En).is_empty());assert!(apply(&mut q,NotificationCommand::ClearRead));
        assert_eq!(q.entries.len(),0);
    }
    #[test]
    fn rendering_localizes_without_mutation_and_has_no_raw_payload(){
        let mut q=Inbox::default();q.push(Panel::Explorer,Kind::WorkspaceWriteUncertain);
        assert!(apply(&mut q,NotificationCommand::Toggle));
        let en=q.rows(Locale::En);let es=q.rows(Locale::Es);
        assert_ne!(en[0].text,es[0].text);assert_eq!(en[0].control,es[0].control);
        assert_eq!(en[0].severity,NotificationSeverity::Error);assert_eq!(q.unread(),1);
        assert!(q.summary(Locale::Es).contains("1"));
    }
    #[test]
    fn revision_exhaustion_fails_closed(){
        let mut q=Inbox::default();q.revision=u64::MAX;
        q.push(Panel::Source,Kind::PageFailed);assert!(q.entries.is_empty());
        assert!(q.action(NotificationCommand::Toggle).is_none());
    }
    #[test]
    fn model_records_fixture_error_and_window_failure_without_replaying_on_render()->std::io::Result<()>{
        let t=tempfile::tempdir()?;std::fs::write(t.path().join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        let mut m=crate::Model::new(t.path().to_path_buf())?;
        assert!(m.dispatch(Action::Select(Panel::Chat)));assert!(m.display().error.is_some());
        m.report_window_failure();assert_eq!(m.notifications.unread(),2);
        assert!(m.dispatch(m.notification_controls()[0].action.expect("toggle")));
        assert_eq!(m.notification_rows().len(),2);
        let before=m.notifications.revision;
        assert!(m.dispatch(Action::SetLocale(Locale::Es)));
        assert_eq!(m.notifications.revision,before);
        assert_eq!(m.fork_window()?.notifications.unread(),0);
        Ok(())
    }
}
