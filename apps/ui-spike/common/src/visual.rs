//! F00a isolated declarative visual fixture projection, not the product
//! ResponseBlock wire contract. No file/network/HTML/SVG/JS/model execution.
use crate::{Locale,Text};
use serde_json::Value;

const MAX_BYTES:usize=8192;
const MAX_ITEMS:usize=8;
const MAX_LABEL:usize=160;
const MAX_VALUE:u64=1_000_000;
#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash,Default)]
pub enum VisualSample {#[default] Flow,Data,Question,Checklist}
impl VisualSample {
    pub const ALL:[Self;4]=[Self::Flow,Self::Data,Self::Question,Self::Checklist];
    pub fn id(self)->&'static str {match self {Self::Flow=>"visual-flow",Self::Data=>"visual-data",Self::Question=>"visual-question",Self::Checklist=>"visual-checklist"}}
    pub fn label(self)->Text {match self {Self::Flow=>Text::VisualFlow,Self::Data=>Text::VisualData,Self::Question=>Text::VisualQuestion,Self::Checklist=>Text::VisualChecklist}}
    fn fixture(self)->&'static str {
        match self {
            Self::Flow=>r#"{"v":1,"kind":"flow","fallback":"Input → Validate → Review → Result (example only).","items":[["input","Input"],["validate","Validate"],["review","Review"],["result","Result"]],"edges":[["input","validate"],["validate","review"],["review","result"]]}"#,
            Self::Data=>r#"{"v":1,"kind":"data","fallback":"Illustrative counts: Alpha 12, Beta 5, Gamma 8, Delta 0.","unit":"items","items":[["Alpha",12],["Beta",5],["Gamma",8],["Delta",0]]}"#,
            Self::Question=>r#"{"v":1,"kind":"question","fallback":"Choose a sample review format and optional sections. No authorization.","items":[["format","Choose review format",["Brief","Detailed"]],["sections","Optional sections",["Examples","Limitations","Test plan"]]]}"#,
            Self::Checklist=>r#"{"v":1,"kind":"checklist","fallback":"Example checklist: read fixture, note uncertainties, draft checks. Not execution evidence.","items":["Read fixture","Note uncertainties","Draft checks"]}"#,
        }
    }
}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
enum ParseError {Size,Json,Shape,Version,Kind,Bounds,Reference}
#[derive(Debug,Clone,PartialEq,Eq)]
enum Payload {
    Flow(Vec<String>),
    Data{unit:String,items:Vec<(String,u64)>},
    Question{prompt:String,single:Vec<String>,optional:String,multi:Vec<String>},
    Checklist(Vec<String>),
}
#[derive(Debug,Clone,PartialEq,Eq)]
struct Block {fallback:String,payload:Payload}
fn exact(v:&Value,keys:&[&str])->bool {
    v.as_object().is_some_and(|o|o.len()==keys.len() && keys.iter().all(|k|o.contains_key(*k)))
}
fn list(v:&Value,min:usize,max:usize)->Result<&[Value],ParseError> {
    v.as_array().filter(|a|(min..=max).contains(&a.len())).map(Vec::as_slice).ok_or(ParseError::Bounds)
}
fn label(v:&Value,max:usize)->Result<&str,ParseError> {
    v.as_str().filter(|s|!s.trim().is_empty() && s.len()<=max && !s.chars().any(|c|c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')))
        .ok_or(ParseError::Bounds)
}
fn id(v:&Value)->Result<&str,ParseError> {
    let s=label(v,32)?;
    if !s.bytes().all(|c|c.is_ascii_lowercase() || c.is_ascii_digit() || c==b'-') {return Err(ParseError::Shape);}
    Ok(s)
}
fn unique_labels(v:&Value,min:usize,max:usize)->Result<Vec<String>,ParseError> {
    let mut result=Vec::new();
    for x in list(v,min,max)? {
        let s=label(x,MAX_LABEL)?;
        if result.iter().any(|y|y==s) {return Err(ParseError::Shape);}
        result.push(s.to_owned());
    }
    Ok(result)
}
impl Block {
    fn parse(source:&str)->Result<Self,ParseError> {
        if source.len()>MAX_BYTES {return Err(ParseError::Size);}
        let v:Value=serde_json::from_str(source).map_err(|_|ParseError::Json)?;
        if v["v"].as_u64()!=Some(1) {return Err(ParseError::Version);}
        let fallback=label(&v["fallback"],512)?.to_owned();
        let kind=v["kind"].as_str().ok_or(ParseError::Kind)?;
        let payload=match kind {
            "flow"=>{
                if !exact(&v,&["v","kind","fallback","items","edges"]) {return Err(ParseError::Shape);}
                let mut ids=Vec::new();let mut nodes=Vec::new();
                for node in list(&v["items"],2,MAX_ITEMS)? {
                    let p=list(node,2,2)?;let key=id(&p[0])?;
                    if ids.contains(&key) {return Err(ParseError::Reference);}
                    ids.push(key);nodes.push(label(&p[1],MAX_LABEL)?.to_owned());
                }
                // Deliberately only one linear chain: no arbitrary layout algorithm,
                // cycles, branches, external edges, or resource references.
                let edges=list(&v["edges"],ids.len()-1,ids.len()-1)?;
                for (i,edge) in edges.iter().enumerate() {
                    let pair=list(edge,2,2)?;
                    if id(&pair[0])?!=ids[i] || id(&pair[1])?!=ids[i+1] {return Err(ParseError::Reference);}
                }
                Payload::Flow(nodes)
            }
            "data"=>{
                if !exact(&v,&["v","kind","fallback","unit","items"]) {return Err(ParseError::Shape);}
                let unit=label(&v["unit"],24)?.to_owned();
                let mut items=Vec::new();
                for entry in list(&v["items"],1,MAX_ITEMS)? {
                    let pair=list(entry,2,2)?;let key=label(&pair[0],MAX_LABEL)?;
                    if items.iter().any(|(s,_)|s==key) {return Err(ParseError::Shape);}
                    let value=pair[1].as_u64().filter(|&n|n<=MAX_VALUE).ok_or(ParseError::Bounds)?;
                    items.push((key.to_owned(),value));
                }
                Payload::Data{unit,items}
            }
            "question"=>{
                if !exact(&v,&["v","kind","fallback","items"]) {return Err(ParseError::Shape);}
                let groups=list(&v["items"],2,2)?;
                let a=list(&groups[0],3,3)?;let b=list(&groups[1],3,3)?;
                if id(&a[0])?!="format" || id(&b[0])?!="sections" {return Err(ParseError::Shape);}
                Payload::Question{prompt:label(&a[1],MAX_LABEL)?.to_owned(),single:unique_labels(&a[2],2,MAX_ITEMS)?,
                    optional:label(&b[1],MAX_LABEL)?.to_owned(),multi:unique_labels(&b[2],1,MAX_ITEMS)?}
            }
            "checklist"=>{
                if !exact(&v,&["v","kind","fallback","items"]) {return Err(ParseError::Shape);}
                Payload::Checklist(unique_labels(&v["items"],1,MAX_ITEMS)?)
            }
            _=>return Err(ParseError::Kind),
        };
        Ok(Self{fallback,payload})
    }
}
#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash,Default)]
pub enum VisualSort {#[default] Original,Ascending,Descending}
impl VisualSort {
    pub fn label(self)->Text {match self {Self::Original=>Text::VisualOriginal,Self::Ascending=>Text::VisualAscending,Self::Descending=>Text::VisualDescending}}
}
#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash,Default)]
pub enum QuestionState {#[default] Pending,Answered,Cancelled}
impl QuestionState {
    pub fn label(self)->Text {match self {Self::Pending=>Text::VisualPending,Self::Answered=>Text::VisualAnswered,Self::Cancelled=>Text::VisualCancelled}}
}
#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash)]
pub enum VisualCommand {Sample(VisualSample),Fallback,Table,Sort(VisualSort),Single(u8),Multi(u8),Submit,Cancel,Check(u8)}
#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash)]
pub enum VisualMark {Plain,Node,Arrow,Metric,Bar(u8),Table,Radio(bool),Option(bool)}
#[derive(Debug,Clone,PartialEq,Eq,Hash)]
pub struct VisualLine {pub label:String,pub value:String,pub mark:VisualMark,pub command:Option<VisualCommand>}
impl VisualLine {
    fn plain(label:impl Into<String>)->Self {Self{label:label.into(),value:String::new(),mark:VisualMark::Plain,command:None}}
    fn item(label:impl Into<String>,value:impl Into<String>,mark:VisualMark,command:Option<VisualCommand>)->Self {
        Self{label:label.into(),value:value.into(),mark,command}
    }
    pub fn text(&self)->String {
        let label=match self.mark {VisualMark::Radio(true)=>format!("(●) {}",self.label),VisualMark::Radio(false)=>format!("( ) {}",self.label),VisualMark::Option(true)=>format!("[x] {}",self.label),VisualMark::Option(false)=>format!("[ ] {}",self.label),_=>self.label.clone()};
        if self.value.is_empty() {label} else {format!("{label} · {}",self.value)}
    }
}
#[derive(Default)]
pub(crate) struct VisualState {
    pub sample:VisualSample,
    pub revision:u64,
    block:Option<Block>,
    pub fallback:bool,
    pub table:bool,
    pub sort:VisualSort,
    pub question:QuestionState,
    single:Option<u8>,
    multi:u8,
    checks:u8,
}
impl VisualState {
    pub fn advance(&mut self)->bool {
        let Some(next)=self.revision.checked_add(1) else{return false;};
        self.revision=next;true
    }
    pub fn enter(&mut self) {let _=self.advance();self.load();}
    fn load(&mut self) {self.block=Block::parse(self.sample.fixture()).ok();}
    pub fn allowed(&self,command:VisualCommand)->bool {
        if self.revision==u64::MAX {return false;}
        if let VisualCommand::Sample(sample)=command {return self.sample!=sample;}
        let Some(block)=&self.block else{return false;};
        if command==VisualCommand::Fallback {return true;}
        if self.fallback {return false;}
        match (&block.payload,command) {
            (Payload::Data{..},VisualCommand::Table)=>true,
            (Payload::Data{..},VisualCommand::Sort(sort))=>self.sort!=sort,
            (Payload::Question{single,..},VisualCommand::Single(i))=>self.question==QuestionState::Pending && usize::from(i)<single.len() && self.single!=Some(i),
            (Payload::Question{multi,..},VisualCommand::Multi(i))=>self.question==QuestionState::Pending && usize::from(i)<multi.len(),
            (Payload::Question{..},VisualCommand::Submit)=>self.question==QuestionState::Pending && self.single.is_some(),
            (Payload::Question{..},VisualCommand::Cancel)=>self.question==QuestionState::Pending,
            (Payload::Checklist(items),VisualCommand::Check(i))=>usize::from(i)<items.len(),
            _=>false,
        }
    }
    pub fn apply(&mut self,command:VisualCommand)->bool {
        if !self.allowed(command) || !self.advance() {return false;}
        match command {
            VisualCommand::Sample(sample)=>{self.sample=sample;self.fallback=false;self.load();}
            VisualCommand::Fallback=>self.fallback=!self.fallback,
            VisualCommand::Table=>self.table=!self.table,
            VisualCommand::Sort(sort)=>self.sort=sort,
            VisualCommand::Single(i)=>self.single=Some(i),
            VisualCommand::Multi(i)=>self.multi^=1u8<<i,
            VisualCommand::Submit=>self.question=QuestionState::Answered,
            VisualCommand::Cancel=>{self.question=QuestionState::Cancelled;self.single=None;self.multi=0;}
            VisualCommand::Check(i)=>self.checks^=1u8<<i,
        }
        true
    }
    pub fn lines(&self,locale:Locale)->Vec<VisualLine> {
        let t=|key|locale.text(key);
        let mut lines=vec![VisualLine::plain(t(Text::VisualNotice))];
        let Some(block)=&self.block else {
            lines.push(VisualLine::plain(t(Text::VisualRejected)));
            return lines;
        };
        if self.fallback {lines.push(VisualLine::plain(block.fallback.clone()));}
        match &block.payload {
            Payload::Flow(nodes)=>{
                if !self.fallback {
                    for (i,node) in nodes.iter().enumerate() {
                        if i>0 {lines.push(VisualLine::item("↓","",VisualMark::Arrow,None));}
                        lines.push(VisualLine::item(node.clone(),"",VisualMark::Node,None));
                    }
                }
            }
            Payload::Data{unit,items}=>{
                let sum:u64=items.iter().map(|(_,n)|n).sum();
                lines.push(VisualLine::item(t(Text::VisualTotal),format!("{sum} {unit}"),if self.fallback{VisualMark::Plain}else{VisualMark::Metric},None));
                let mut sorted:Vec<_>=items.iter().collect();
                match self.sort {VisualSort::Original=>{},VisualSort::Ascending=>sorted.sort_by_key(|(_,n)|*n),VisualSort::Descending=>sorted.sort_by_key(|(_,n)|std::cmp::Reverse(*n))}
                let max=items.iter().map(|(_,n)|*n).max().unwrap_or(0);
                if self.table && !self.fallback {lines.push(VisualLine::item(t(Text::VisualCategory),t(Text::VisualValue),VisualMark::Table,None));}
                for (name,n) in sorted {
                    let percent=if max==0 {0}else{(n*100/max) as u8};
                    let mark=if self.fallback{VisualMark::Plain}else if self.table{VisualMark::Table}else{VisualMark::Bar(percent)};
                    lines.push(VisualLine::item(name.clone(),format!("{n} {unit}"),mark,None));
                }
            }
            Payload::Question{prompt,single,optional,multi}=>{
                lines.push(VisualLine::plain(t(self.question.label())));
                lines.push(VisualLine::plain(format!("{} · {}",prompt,t(Text::VisualRequired))));
                for (i,name) in single.iter().enumerate() {
                    let selected=self.single==Some(i as u8);
                    let command=VisualCommand::Single(i as u8);
                    lines.push(VisualLine::item(name.clone(),"",VisualMark::Radio(selected),self.allowed(command).then_some(command)));
                }
                lines.push(VisualLine::plain(format!("{} · {}",optional,t(Text::VisualOptional))));
                for (i,name) in multi.iter().enumerate() {
                    let selected=self.multi & (1u8<<i)!=0;let command=VisualCommand::Multi(i as u8);
                    lines.push(VisualLine::item(name.clone(),"",VisualMark::Option(selected),self.allowed(command).then_some(command)));
                }
                lines.push(VisualLine::plain(t(Text::VisualNoConsent)));
            }
            Payload::Checklist(items)=>{
                for (i,name) in items.iter().enumerate() {
                    let command=VisualCommand::Check(i as u8);
                    lines.push(VisualLine::item(name.clone(),"",VisualMark::Option(self.checks & (1u8<<i)!=0),self.allowed(command).then_some(command)));
                }
                lines.push(VisualLine::plain(format!("{}: {}/{}",t(Text::VisualMarked),self.checks.count_ones(),items.len())));
            }
        }
        if self.fallback {return lines.into_iter().map(|line|VisualLine::plain(line.text())).collect();}
        lines
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn all_fixtures_validate_and_bound_rows() {
        for sample in VisualSample::ALL {
            assert!(Block::parse(sample.fixture()).is_ok());
            let mut s=VisualState{sample,..VisualState::default()};s.enter();
            assert!(s.lines(Locale::En).len()<=20);
        }
    }
    #[test]
    fn rejects_unknown_fields_bad_version_and_noninteger_values() {
        let data=VisualSample::Data.fixture();
        for bad in [data.replace("\"v\":1","\"v\":2"),data.replace("\"v\":1","\"v\":1,\"action\":\"run\""),data.replace("12","-1"),data.replace("12","1.5"),data.replace("12","1000001")] {
            assert!(Block::parse(&bad).is_err());
        }
        assert_eq!(Block::parse(&" ".repeat(MAX_BYTES+1)),Err(ParseError::Size));
    }
    #[test]
    fn rejects_invalid_edges_duplicates_and_cycles() {
        let flow=VisualSample::Flow.fixture();
        for bad in [flow.replace("[\"validate\",\"review\"]","[\"validate\",\"input\"]"),flow.replace("[\"review\",\"result\"]","[\"review\",\"missing\"]"),flow.replace("[\"review\",\"Review\"]","[\"input\",\"Review\"]")] {
            assert!(Block::parse(&bad).is_err());
        }
    }
    #[test]
    fn chart_sort_preserves_units_totals_and_zero() {
        let mut s=VisualState{sample:VisualSample::Data,..VisualState::default()};s.enter();
        assert!(s.apply(VisualCommand::Sort(VisualSort::Ascending)));
        let rows=s.lines(Locale::En);
        assert!(rows.iter().any(|r|r.value=="25 items"));
        assert_eq!(rows.iter().find(|r|matches!(r.mark,VisualMark::Bar(_))).map(|r|r.mark),Some(VisualMark::Bar(0)));
        assert!(s.apply(VisualCommand::Table));assert!(s.lines(Locale::En).iter().any(|r|r.mark==VisualMark::Table));
    }
    #[test]
    fn explicit_question_submission_and_cancel_are_terminal() {
        let mut s=VisualState{sample:VisualSample::Question,..VisualState::default()};s.enter();
        assert!(!s.apply(VisualCommand::Submit));
        assert!(!s.apply(VisualCommand::Single(8)));
        assert!(s.apply(VisualCommand::Single(0)));
        assert!(s.apply(VisualCommand::Submit)); // optional multi may be unanswered
        assert_eq!(s.question,QuestionState::Answered);
        assert!(!s.apply(VisualCommand::Submit));assert!(!s.apply(VisualCommand::Multi(0)));
        let mut other=VisualState{sample:VisualSample::Question,..VisualState::default()};other.enter();
        assert!(other.apply(VisualCommand::Single(1)));assert!(other.apply(VisualCommand::Cancel));
        assert_eq!(other.question,QuestionState::Cancelled);assert!(other.single.is_none());
        assert!(!other.apply(VisualCommand::Submit));
    }
    #[test]
    fn fallback_is_read_only_and_checklist_does_not_change_question() {
        let mut s=VisualState{sample:VisualSample::Checklist,..VisualState::default()};s.enter();
        assert!(s.apply(VisualCommand::Check(0)));assert!(s.apply(VisualCommand::Fallback));
        assert!(!s.apply(VisualCommand::Check(1)));assert!(s.lines(Locale::Es).iter().all(|r|r.command.is_none() && r.mark==VisualMark::Plain));
        assert!(s.apply(VisualCommand::Sample(VisualSample::Question)));
        assert_eq!(s.question,QuestionState::Pending);assert!(!s.allowed(VisualCommand::Submit));
    }
}
