//! Read-only synthetic audit projection. No daemon events, persisted audit
//! records, raw command arguments, provider payloads, secrets, or replay.
use crate::{Locale,Text,Key,unicode};
const MAX_QUERY:usize=128;
const PAGE:usize=6;
#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash)]
pub enum AuditRun {Review,Checks}
impl AuditRun {
    pub fn id(self)->&'static str {match self {Self::Review=>"sample-review",Self::Checks=>"sample-checks"}}
    pub fn label(self)->Text {match self {Self::Review=>Text::AuditReviewRun,Self::Checks=>Text::AuditCheckRun}}
}
#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash)]
pub enum AuditKind {Lifecycle,Model,Tool,Approval,Diagnostic}
impl AuditKind {
    pub const ALL:[Self;5]=[Self::Lifecycle,Self::Model,Self::Tool,Self::Approval,Self::Diagnostic];
    pub fn id(self)->&'static str {match self {Self::Lifecycle=>"audit-lifecycle",Self::Model=>"audit-model",Self::Tool=>"audit-tool",Self::Approval=>"audit-approval",Self::Diagnostic=>"audit-diagnostic"}}
    pub fn label(self)->Text {match self {Self::Lifecycle=>Text::AuditLifecycle,Self::Model=>Text::AgentModel,Self::Tool=>Text::AuditTools,Self::Approval=>Text::AgentApprovals,Self::Diagnostic=>Text::AuditDiagnostics}}
}
#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash)]
pub enum AuditOutcome {Example,Waiting,Denied,Failed,Finished}
impl AuditOutcome {
    fn label(self)->Text {match self {Self::Example=>Text::AuditExample,Self::Waiting=>Text::AuditWaiting,Self::Denied=>Text::AuditDenied,Self::Failed=>Text::AgentFailed,Self::Finished=>Text::AgentSucceeded}}
}
#[derive(Debug,Clone,Copy)]
struct Event {
    id:u8,run:AuditRun,seq:u8,parent:Option<u8>,kind:AuditKind,
    outcome:AuditOutcome,title:Text,detail:Text,
}
use AuditRun::{Review,Checks};
use AuditKind::{Lifecycle,Model,Tool,Approval,Diagnostic};
use AuditOutcome::{Example,Waiting,Denied,Failed,Finished};
const EVENTS:[Event;12]=[
    Event{id:1,run:Review,seq:1,parent:None,kind:Lifecycle,outcome:Example,title:Text::AuditQueued,detail:Text::AuditQueueDetail},
    Event{id:2,run:Review,seq:2,parent:Some(1),kind:Model,outcome:Example,title:Text::AuditModelRequested,detail:Text::AuditModelDetail},
    Event{id:3,run:Review,seq:3,parent:Some(2),kind:Tool,outcome:Example,title:Text::AuditReadRequested,detail:Text::AuditReadDetail},
    Event{id:4,run:Review,seq:4,parent:Some(3),kind:Tool,outcome:Finished,title:Text::AuditReadResult,detail:Text::AuditReadResultDetail},
    Event{id:5,run:Review,seq:5,parent:Some(2),kind:Approval,outcome:Waiting,title:Text::AuditWriteRequested,detail:Text::AuditWriteDetail},
    Event{id:6,run:Review,seq:6,parent:Some(5),kind:Approval,outcome:Denied,title:Text::AuditWriteDenied,detail:Text::AuditDeniedDetail},
    Event{id:7,run:Review,seq:7,parent:Some(6),kind:Lifecycle,outcome:Finished,title:Text::AuditCompleted,detail:Text::AuditCompleteDetail},
    Event{id:8,run:Checks,seq:1,parent:None,kind:Lifecycle,outcome:Example,title:Text::AuditQueued,detail:Text::AuditQueueDetail},
    Event{id:9,run:Checks,seq:2,parent:Some(8),kind:Tool,outcome:Example,title:Text::AuditTestRequested,detail:Text::AuditTestDetail},
    Event{id:10,run:Checks,seq:3,parent:Some(9),kind:Diagnostic,outcome:Failed,title:Text::AuditUnavailable,detail:Text::AuditUnavailableDetail},
    Event{id:11,run:Checks,seq:4,parent:Some(10),kind:Diagnostic,outcome:Waiting,title:Text::AuditReviewNeeded,detail:Text::AuditReviewDetail},
    Event{id:12,run:Checks,seq:5,parent:Some(11),kind:Lifecycle,outcome:Failed,title:Text::AuditStopped,detail:Text::AuditStoppedDetail},
];
fn event(id:u8)->Option<&'static Event>{EVENTS.iter().find(|e|e.id==id)}
fn validate(events:&[Event])->bool {
    if events.is_empty() || events.len()>32{return false;}
    let mut previous=[0u8;2];
    for (i,e) in events.iter().enumerate(){
        if e.id==0 || events[..i].iter().any(|p|p.id==e.id){return false;}
        let run=if e.run==Review{0}else{1};
        if previous[run].checked_add(1)!=Some(e.seq){return false;}
        previous[run]=e.seq;
        if e.seq==1 {
            if e.parent.is_some() || e.kind!=Lifecycle{return false;}
        } else if !e.parent.is_some_and(|id|events[..i].iter().any(|p|p.id==id && p.run==e.run)){return false;}
    }
    true
}
#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash)]
pub enum AuditCommand {Run(Option<AuditRun>),Kind(Option<AuditKind>),Attention,Reverse,Previous,Next,Inspect(u8),Back,ClearQuery}
#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash)]
pub struct AuditToken {pub revision:u64}
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct AuditLine {pub text:String,pub command:Option<AuditCommand>}
impl AuditLine {
    fn plain(text:impl Into<String>)->Self {Self{text:text.into(),command:None}}
    fn action(text:impl Into<String>,command:AuditCommand)->Self {Self{text:text.into(),command:Some(command)}}
}
#[derive(Default)]
pub(crate) struct AuditState {
    pub revision:u64,
    pub run:Option<AuditRun>,
    pub kind:Option<AuditKind>,
    pub attention:bool,
    pub reverse:bool,
    pub page:usize,
    pub detail:Option<u8>,
    query:String,
    valid:bool,
}
impl AuditState {
    pub fn advance(&mut self)->bool {let Some(next)=self.revision.checked_add(1)else{return false;};self.revision=next;true}
    pub fn enter(&mut self){let _=self.advance();self.valid=validate(&EVENTS);}
    pub fn locale_changed(&mut self){self.page=0;self.detail=None;let _=self.advance();}
    pub fn token(&self)->Option<AuditToken>{(self.valid && self.detail.is_none() && self.revision!=u64::MAX).then_some(AuditToken{revision:self.revision})}
    pub fn query(&self)->&str{&self.query}
    pub fn key(&mut self,token:AuditToken,key:Key<'_>)->bool {
        if self.token()!=Some(token){return false;}
        match key {
            Key::Insert(s)|Key::Paste(s)=>{
                if s.is_empty() || s.chars().any(char::is_control) || self.query.len().saturating_add(s.len())>MAX_QUERY{return false;}
                self.query.push_str(s);
            }
            Key::Backspace=>{if self.query.is_empty(){return false;}self.query.truncate(unicode::previous(&self.query,self.query.len()));}
            Key::Escape=>{if self.query.is_empty(){return false;}self.query.clear();}
            _=>return false,
        }
        self.page=0;self.advance()
    }
    fn matching(&self,locale:Locale)->Vec<&'static Event>{
        if !self.valid{return Vec::new();}
        let q=self.query.trim().to_lowercase();
        let mut results:Vec<_>=EVENTS.iter().filter(|e|{
            self.run.is_none_or(|run|run==e.run) && self.kind.is_none_or(|kind|kind==e.kind)
            && (!self.attention || matches!(e.outcome,Waiting|Denied|Failed))
            && (q.is_empty() || [locale.text(e.title),locale.text(e.detail),locale.text(e.kind.label()),e.run.id(),locale.text(e.outcome.label())].iter().any(|s|s.to_lowercase().contains(&q)))
        }).collect();
        if self.reverse{results.reverse();}
        results
    }
    fn visible(&self,locale:Locale)->Vec<&'static Event>{self.matching(locale).into_iter().skip(self.page).take(PAGE).collect()}
    pub fn allowed(&self,command:AuditCommand,locale:Locale)->bool {
        if !self.valid || self.revision==u64::MAX{return false;}
        if self.detail.is_some(){return command==AuditCommand::Back;}
        match command {
            AuditCommand::Run(run)=>self.run!=run,
            AuditCommand::Kind(kind)=>self.kind!=kind,
            AuditCommand::Attention|AuditCommand::Reverse=>true,
            AuditCommand::Previous=>self.page>=PAGE,
            AuditCommand::Next=>self.page.saturating_add(PAGE)<self.matching(locale).len(),
            AuditCommand::Inspect(id)=>self.visible(locale).iter().any(|e|e.id==id),
            AuditCommand::ClearQuery=>!self.query.is_empty(),
            AuditCommand::Back=>false,
        }
    }
    pub fn apply(&mut self,command:AuditCommand,locale:Locale)->bool {
        if !self.allowed(command,locale) || !self.advance(){return false;}
        match command {
            AuditCommand::Run(run)=>{self.run=run;self.page=0;}
            AuditCommand::Kind(kind)=>{self.kind=kind;self.page=0;}
            AuditCommand::Attention=>{self.attention=!self.attention;self.page=0;}
            AuditCommand::Reverse=>{self.reverse=!self.reverse;self.page=0;}
            AuditCommand::Previous=>self.page-=PAGE,
            AuditCommand::Next=>self.page+=PAGE,
            AuditCommand::Inspect(id)=>self.detail=Some(id),
            AuditCommand::Back=>self.detail=None,
            AuditCommand::ClearQuery=>{self.query.clear();self.page=0;}
        }
        true
    }
    pub fn lines(&self,locale:Locale)->Vec<AuditLine>{
        let t=|key|locale.text(key);
        let mut rows=vec![AuditLine::plain(t(Text::AuditNotice))];
        if !self.valid{rows.push(AuditLine::plain(t(Text::AuditInvalid)));return rows;}
        if let Some(e)=self.detail.and_then(event){
            rows.push(AuditLine::plain(format!("event-{:02} · {} · {}",e.id,t(e.title),t(e.outcome.label()))));
            rows.push(AuditLine::plain(format!("{}: {} · {}: {}",t(Text::AuditRunLabel),e.run.id(),t(Text::AuditSequence),e.seq)));
            rows.push(AuditLine::plain(format!("{}: {}",t(Text::AgentParent),e.parent.map_or_else(||"—".into(),|id|format!("event-{id:02}")))));
            rows.push(AuditLine::plain(format!("{}: {}",t(Text::AuditCategory),t(e.kind.label()))));
            rows.push(AuditLine::plain(t(e.detail)));
            rows.push(AuditLine::plain(format!("{} / {} / {} / {}: {}",t(Text::AgentSampleTime),t(Text::AgentElapsed),t(Text::ContextTokens),t(Text::AgentModel),t(Text::ContextUnknown))));
            rows.push(AuditLine::plain(t(Text::AuditNoPayload)));
        } else {
            let count=self.matching(locale).len();
            rows.push(AuditLine::plain(format!("{}: {} / {} · {}: {}",t(Text::AuditMatching),count,EVENTS.len(),t(Text::Rows),self.page/PAGE+1)));
            for e in self.visible(locale){
                rows.push(AuditLine::action(format!("event-{:02} · {} #{} · {} · {} · {}",e.id,e.run.id(),e.seq,t(e.kind.label()),t(e.title),t(e.outcome.label())),AuditCommand::Inspect(e.id)));
            }
            if count==0{rows.push(AuditLine::plain(t(Text::NoMatches)));}
            rows.push(AuditLine::plain(t(Text::AuditOrderNotice)));
        }
        rows
    }
    // Export fixed descriptive metadata only; never raw payloads or search input.
    // The exported scope is explicit; detail export is exactly one event.
    pub fn export(&self,token:AuditToken,locale:Locale)->Option<String>{
        if !self.valid || self.revision==u64::MAX || token.revision!=self.revision{return None;}
        let events=if let Some(id)=self.detail{vec![event(id)?]}else{self.visible(locale)};
        let mut text=String::from("SYNTHETIC AUDIT EXAMPLE — NOT EXECUTION EVIDENCE\n");
        text.push_str(if self.detail.is_some(){"Scope: selected event\n"}else{"Scope: current filtered page\n"});
        for e in events{
            text.push_str(&format!("event-{:02} | {} | seq={} | parent={} | {} | {} | {}\n",e.id,e.run.id(),e.seq,e.parent.map_or_else(||"-".into(),|id|format!("event-{id:02}")),locale.text(e.kind.label()),locale.text(e.title),locale.text(e.outcome.label())));
        }
        Some(text)
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn validates_order_and_rejects_duplicate_gap_cross_run_parent(){
        assert!(validate(&EVENTS));
        let mut bad=EVENTS;bad[1].id=1;assert!(!validate(&bad));
        let mut bad=EVENTS;bad[1].seq=3;assert!(!validate(&bad));
        let mut bad=EVENTS;bad[8].parent=Some(1);assert!(!validate(&bad));
        let mut bad=EVENTS;bad[1].parent=Some(3);assert!(!validate(&bad));
    }
    #[test]fn pagination_filter_and_reverse_preserve_event_identity(){
        let mut s=AuditState::default();s.enter();let l=Locale::En;
        assert_eq!(s.visible(l).len(),6);assert!(s.apply(AuditCommand::Next,l));
        assert_eq!(s.visible(l).first().map(|e|e.id),Some(7));
        assert!(!s.allowed(AuditCommand::Inspect(1),l));
        assert!(s.apply(AuditCommand::Run(Some(Checks)),l));assert_eq!(s.page,0);
        assert!(s.apply(AuditCommand::Reverse,l));assert_eq!(s.visible(l).first().map(|e|e.id),Some(12));
        assert!(!s.allowed(AuditCommand::Next,l));
    }
    #[test]fn attention_and_kind_intersect_and_detail_is_read_only(){
        let mut s=AuditState::default();s.enter();let l=Locale::En;
        assert!(s.apply(AuditCommand::Attention,l));assert!(s.apply(AuditCommand::Kind(Some(Approval)),l));
        assert_eq!(s.matching(l).iter().map(|e|e.id).collect::<Vec<_>>(),vec![5,6]);
        assert!(s.apply(AuditCommand::Inspect(6),l));assert!(s.lines(l).iter().all(|r|r.command.is_none()));
        assert!(!s.apply(AuditCommand::Inspect(5),l));assert!(s.apply(AuditCommand::Back,l));
    }
    #[test]fn query_is_bounded_and_stale_tokens_fail(){
        let mut s=AuditState::default();s.enter();let l=Locale::En;let tok=s.token().expect("query");
        assert!(!s.key(tok,Key::Paste(&"x".repeat(129))));assert!(!s.key(tok,Key::Paste("a\nb")));
        assert!(s.key(tok,Key::Insert("sample-checks")));assert!(!s.key(tok,Key::Backspace));
        assert_eq!(s.matching(l).len(),5);s.locale_changed();assert_eq!(s.page,0);
    }
    #[test]fn export_is_scoped_and_excludes_query_and_payload(){
        let mut s=AuditState::default();s.enter();let l=Locale::En;
        let tok=s.token().expect("query");assert!(s.key(tok,Key::Insert("review")));
        assert!(s.export(tok,l).is_none());
        let tok=s.token().expect("query");let out=s.export(tok,l).expect("export");
        assert!(out.starts_with("SYNTHETIC AUDIT EXAMPLE"));assert!(!out.contains("Scope: selected event"));
        assert!(!out.contains("query="));
        assert!(s.apply(AuditCommand::Inspect(1),l));
        let out=s.export(AuditToken{revision:s.revision},l).expect("detail");
        assert!(out.contains("Scope: selected event"));assert_eq!(out.lines().count(),3);
    }
}
