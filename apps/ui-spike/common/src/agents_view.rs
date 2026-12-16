//! Isolated F00a agent/task inspection. Fixed synthetic topology only.
//! No scheduler, IPC, process, grants, cancellation or runtime authority.
use crate::{Locale,Text};

#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash)]
pub enum TaskId {Supervisor,Explore,Review,Implement,Tests,Integrate,Research,Optional}
impl TaskId {
    pub const ALL:[Self;8]=[Self::Supervisor,Self::Explore,Self::Review,Self::Implement,Self::Tests,Self::Integrate,Self::Research,Self::Optional];
    pub fn index(self)->usize {match self {Self::Supervisor=>0,Self::Explore=>1,Self::Review=>2,Self::Implement=>3,Self::Tests=>4,Self::Integrate=>5,Self::Research=>6,Self::Optional=>7}}
    pub fn id(self)->&'static str {match self {Self::Supervisor=>"sample-supervisor",Self::Explore=>"sample-explore",Self::Review=>"sample-review",Self::Implement=>"sample-implement",Self::Tests=>"sample-tests",Self::Integrate=>"sample-integrate",Self::Research=>"sample-research",Self::Optional=>"sample-optional"}}
    pub fn label(self)->Text {match self {Self::Supervisor=>Text::AgentSupervisor,Self::Explore=>Text::AgentExplore,Self::Review=>Text::AgentReview,Self::Implement=>Text::AgentImplement,Self::Tests=>Text::AgentTests,Self::Integrate=>Text::AgentIntegrate,Self::Research=>Text::AgentResearch,Self::Optional=>Text::AgentOptional}}
    pub fn parent(self)->Option<Self> {match self {Self::Supervisor=>None,Self::Tests=>Some(Self::Implement),_=>Some(Self::Supervisor)}}
    pub fn deps(self)->&'static [Self] {
        match self {Self::Review|Self::Implement=>&[Self::Explore],Self::Tests=>&[Self::Implement],Self::Integrate=>&[Self::Review,Self::Tests],_=>&[]}
    }
    pub fn state(self)->TaskState {match self {Self::Supervisor|Self::Review=>TaskState::Running,Self::Explore=>TaskState::Succeeded,Self::Implement=>TaskState::WaitingApproval,Self::Tests|Self::Integrate=>TaskState::Blocked,Self::Research=>TaskState::Failed,Self::Optional=>TaskState::Cancelled}}
    pub fn placement(self)->Text {match self {Self::Supervisor|Self::Implement|Self::Integrate=>Text::AgentCoordinator,Self::Explore|Self::Review=>Text::AgentWorkerA,Self::Tests|Self::Research=>Text::AgentWorkerB,Self::Optional=>Text::ContextUnknown}}
    pub fn detail(self)->Text {match self {Self::Supervisor=>Text::AgentSupervisorDetail,Self::Explore=>Text::AgentExploreDetail,Self::Review=>Text::AgentReviewDetail,Self::Implement=>Text::AgentImplementDetail,Self::Tests=>Text::AgentTestsDetail,Self::Integrate=>Text::AgentIntegrateDetail,Self::Research=>Text::AgentResearchDetail,Self::Optional=>Text::AgentOptionalDetail}}
    fn bit(self)->u8 {1u8<<self.index()}
    fn has_children(self)->bool {Self::ALL.iter().any(|id|id.parent()==Some(self))}
}
#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash)]
pub enum TaskState {Running,Succeeded,WaitingApproval,Blocked,Failed,Cancelled}
impl TaskState {
    pub const ALL:[Self;6]=[Self::Running,Self::Succeeded,Self::WaitingApproval,Self::Blocked,Self::Failed,Self::Cancelled];
    pub fn label(self)->Text {match self {Self::Running=>Text::AgentRunning,Self::Succeeded=>Text::AgentSucceeded,Self::WaitingApproval=>Text::AgentWaiting,Self::Blocked=>Text::AgentBlocked,Self::Failed=>Text::AgentFailed,Self::Cancelled=>Text::AgentCancelled}}
    pub fn attention(self)->bool {matches!(self,Self::WaitingApproval|Self::Blocked|Self::Failed)}
    pub fn terminal(self)->bool {matches!(self,Self::Succeeded|Self::Failed|Self::Cancelled)}
}
#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash,Default)]
pub enum AgentView {#[default] Tasks,Resources,Approvals}
impl AgentView {
    pub const ALL:[Self;3]=[Self::Tasks,Self::Resources,Self::Approvals];
    pub fn id(self)->&'static str {match self {Self::Tasks=>"agents-tasks",Self::Resources=>"agents-resources",Self::Approvals=>"agents-approvals"}}
    pub fn label(self)->Text {match self {Self::Tasks=>Text::AgentTasks,Self::Resources=>Text::AgentResources,Self::Approvals=>Text::AgentApprovals}}
}
#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash,Default)]
pub enum AgentFilter {#[default] All,Running,Attention,Terminal}
impl AgentFilter {
    pub const ALL:[Self;4]=[Self::All,Self::Running,Self::Attention,Self::Terminal];
    pub fn id(self)->&'static str {match self {Self::All=>"agent-all",Self::Running=>"agent-running",Self::Attention=>"agent-attention",Self::Terminal=>"agent-terminal"}}
    pub fn label(self)->Text {match self {Self::All=>Text::AgentAll,Self::Running=>Text::AgentRunning,Self::Attention=>Text::AgentAttention,Self::Terminal=>Text::AgentTerminal}}
    fn matches(self,state:TaskState)->bool {match self {Self::All=>true,Self::Running=>state==TaskState::Running,Self::Attention=>state.attention(),Self::Terminal=>state.terminal()}}
}
#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash)]
pub enum AgentCommand {View(AgentView),Filter(AgentFilter),Inspect(TaskId),ToggleBranch(TaskId),ExpandAll,CollapseAll,Back,ToggleReview(u8),ConfirmReview}
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct AgentLine {pub text:String,pub command:Option<AgentCommand>}
impl AgentLine {
    fn plain(text:impl Into<String>)->Self {Self{text:text.into(),command:None}}
    fn action(text:impl Into<String>,command:AgentCommand)->Self {Self{text:text.into(),command:Some(command)}}
}

/// The fixed ordering is a topological ordering of both parent and dependency
/// graphs. Fail closed if a future fixture violates that order or its state.
fn valid_topology()->bool {
    for (i,id) in TaskId::ALL.into_iter().enumerate() {
        if id.index()!=i || (i==0)!=id.parent().is_none() {return false;}
        if id.parent().is_some_and(|p|p.index()>=i) {return false;}
        let mut seen=0u8;
        for dep in id.deps() {
            if dep.index()>=i || seen & dep.bit()!=0 {return false;}
            seen|=dep.bit();
        }
        let ready=id.deps().iter().all(|d|d.state()==TaskState::Succeeded);
        if id.state()==TaskState::Blocked && ready {return false;}
        if matches!(id.state(),TaskState::Running|TaskState::Succeeded|TaskState::WaitingApproval) && !ready {return false;}
    }
    true
}
#[derive(Default)]
pub(crate) struct AgentState {
    pub view:AgentView,
    pub filter:AgentFilter,
    pub detail:Option<TaskId>,
    pub revision:u64,
    collapsed:u8,
    reviewed:bool,
    review:u8,
    valid:bool,
}
impl AgentState {
    pub fn advance(&mut self)->bool {let Some(next)=self.revision.checked_add(1) else{return false;};self.revision=next;true}
    pub fn enter(&mut self) {let _=self.advance();self.valid=valid_topology();self.review=0;}
    pub fn dismiss_review(&mut self) {if self.review!=0 {self.review=0;let _=self.advance();}}
    pub fn reviewed(&self)->bool {self.reviewed}
    fn visible(&self,id:TaskId)->bool {
        if !self.filter.matches(id.state()) && !TaskId::ALL.into_iter().any(|child|{
            if !self.filter.matches(child.state()) {return false;}
            let mut parent=child.parent();
            while let Some(p)=parent {if p==id {return true;}parent=p.parent();}
            false
        }) {return false;}
        let mut parent=id.parent();
        while let Some(p)=parent {if self.collapsed & p.bit()!=0 {return false;}parent=p.parent();}
        true
    }
    fn branches()->u8 {TaskId::ALL.into_iter().filter(|id|id.has_children()).fold(0,|bits,id|bits|id.bit())}
    pub fn allowed(&self,command:AgentCommand)->bool {
        if !self.valid || self.revision==u64::MAX {return false;}
        match command {
            AgentCommand::View(view)=>view!=self.view,
            AgentCommand::Filter(filter)=>self.view==AgentView::Tasks && self.detail.is_none() && self.filter!=filter,
            AgentCommand::Inspect(id)=>self.view==AgentView::Tasks && self.detail.is_none() && self.visible(id),
            AgentCommand::ToggleBranch(id)=>self.view==AgentView::Tasks && self.detail.is_none() && id.has_children() && self.visible(id),
            AgentCommand::ExpandAll=>self.view==AgentView::Tasks && self.detail.is_none() && self.collapsed!=0,
            AgentCommand::CollapseAll=>self.view==AgentView::Tasks && self.detail.is_none() && self.collapsed!=Self::branches(),
            AgentCommand::Back=>self.view==AgentView::Tasks && self.detail.is_some(),
            AgentCommand::ToggleReview(i)=>self.view==AgentView::Approvals && !self.reviewed && i<3,
            AgentCommand::ConfirmReview=>self.view==AgentView::Approvals && !self.reviewed && self.review==7,
        }
    }
    pub fn apply(&mut self,command:AgentCommand)->bool {
        if !self.allowed(command) || !self.advance() {return false;}
        match command {
            AgentCommand::View(view)=>{self.view=view;self.detail=None;self.review=0;}
            AgentCommand::Filter(filter)=>{self.filter=filter;self.collapsed=0;}
            AgentCommand::Inspect(id)=>self.detail=Some(id),
            AgentCommand::ToggleBranch(id)=>self.collapsed^=id.bit(),
            AgentCommand::ExpandAll=>self.collapsed=0,
            AgentCommand::CollapseAll=>self.collapsed=Self::branches(),
            AgentCommand::Back=>self.detail=None,
            AgentCommand::ToggleReview(i)=>self.review^=1u8<<i,
            AgentCommand::ConfirmReview=>{self.reviewed=true;self.review=0;}
        }
        true
    }
    pub fn summary(&self,locale:Locale)->String {
        TaskState::ALL.into_iter().map(|state|{
            let count=TaskId::ALL.into_iter().filter(|id|id.state()==state).count();
            format!("{}: {count}",locale.text(state.label()))
        }).collect::<Vec<_>>().join(" · ")
    }
    pub fn lines(&self,locale:Locale)->Vec<AgentLine> {
        let t=|key|locale.text(key);
        let mut lines=vec![AgentLine::plain(t(Text::AgentNotice))];
        if !self.valid {lines.push(AgentLine::plain(t(Text::AgentInvalid)));return lines;}
        match self.view {
            AgentView::Tasks=>{
                lines.push(AgentLine::plain(self.summary(locale)));
                if let Some(id)=self.detail {
                    lines.push(AgentLine::plain(format!("{} · {}",t(id.label()),id.id())));
                    lines.push(AgentLine::plain(format!("{}: {}",t(Text::AgentStatus),t(id.state().label()))));
                    let parent=id.parent().map_or_else(||"—".into(),|p|format!("{} · {}",t(p.label()),p.id()));
                    lines.push(AgentLine::plain(format!("{}: {parent}",t(Text::AgentParent))));
                    lines.push(AgentLine::plain(format!("{}: {}",t(Text::AgentPlacement),t(id.placement()))));
                    lines.push(AgentLine::plain(t(id.detail())));
                    lines.push(AgentLine::plain(format!("{}: {}",t(Text::AgentDependencies),id.deps().len())));
                    for dep in id.deps() {
                        lines.push(AgentLine::plain(format!("  {} · {}",t(dep.label()),t(dep.state().label()))));
                    }
                    let dependents:Vec<_>=TaskId::ALL.into_iter().filter(|candidate|candidate.deps().contains(&id)).collect();
                    lines.push(AgentLine::plain(format!("{}: {}",t(Text::AgentDependents),dependents.len())));
                    for next in dependents {lines.push(AgentLine::plain(format!("  {} · {}",t(next.label()),t(next.state().label()))));}
                    lines.push(AgentLine::plain(format!("{} / {} / {}: {}",t(Text::AgentModel),t(Text::ContextTokens),t(Text::AgentElapsed),t(Text::ContextUnknown))));
                } else {
                    for id in TaskId::ALL {
                        if !self.visible(id) {continue;}
                        let mut depth=0;let mut parent=id.parent();
                        while let Some(p)=parent {depth+=1;parent=p.parent();}
                        let indent=" ".repeat(depth);
                        if id.has_children() {
                            let marker=if self.collapsed & id.bit()!=0 {"▸"}else{"▾"};
                            lines.push(AgentLine::action(format!("{indent}{marker} {}",t(id.label())),AgentCommand::ToggleBranch(id)));
                        }
                        let context=if self.filter.matches(id.state()) {""}else{" · ↳"};
                        lines.push(AgentLine::action(format!("{indent}{} · {}{context}",t(id.label()),t(id.state().label())),AgentCommand::Inspect(id)));
                    }
                    lines.push(AgentLine::plain(t(Text::AgentFilterHint)));
                }
            }
            AgentView::Resources=>{
                lines.push(AgentLine::plain(t(Text::AgentTelemetryNotice)));
                for node in [Text::AgentCoordinator,Text::AgentWorkerA,Text::AgentWorkerB] {
                    let assigned=TaskId::ALL.into_iter().filter(|id|id.placement()==node).count();
                    lines.push(AgentLine::plain(format!("{} · {}: {assigned}",t(node),t(Text::AgentExampleAssignments))));
                    lines.push(AgentLine::plain(format!("{} / {} / {}: {}",t(Text::AgentHealth),t(Text::AgentModel),t(Text::AgentLease),t(Text::ContextUnknown))));
                    lines.push(AgentLine::plain(format!("CPU / RAM / GPU / VRAM / NPU: {}",t(Text::ContextUnknown))));
                    lines.push(AgentLine::plain(format!("{} / {} / {}: {}",t(Text::AgentNetwork),t(Text::AgentPower),t(Text::AgentSampleTime),t(Text::ContextUnknown))));
                }
            }
            AgentView::Approvals=>{
                lines.push(AgentLine::plain(format!("{} · {}",t(Text::AgentImplement),t(Text::AgentWaiting))));
                lines.push(AgentLine::plain(t(Text::AgentApprovalScope)));
                lines.push(AgentLine::plain(t(Text::AgentApprovalTarget)));
                lines.push(AgentLine::plain(t(Text::AgentApprovalEffect)));
                lines.push(AgentLine::plain(t(Text::AgentApprovalNoGrant)));
                if self.reviewed {
                    lines.push(AgentLine::plain(t(Text::AgentReviewed)));
                } else {
                    for (i,key) in [Text::AgentCheckScope,Text::AgentCheckTarget,Text::AgentCheckEffect].into_iter().enumerate() {
                        let marker=if self.review & (1u8<<i)!=0 {"[x]"}else{"[ ]"};
                        lines.push(AgentLine::action(format!("{marker} {}",t(key)),AgentCommand::ToggleReview(i as u8)));
                    }
                }
            }
        }
        lines
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn topology_is_ordered_and_blocked_tasks_have_unmet_dependencies() {
        assert!(valid_topology());
        assert_eq!(TaskId::Tests.parent(),Some(TaskId::Implement));
        assert_eq!(TaskId::Integrate.deps(),&[TaskId::Review,TaskId::Tests]);
    }
    #[test]
    fn filters_keep_ancestors_but_hide_unrelated_tasks() {
        let mut s=AgentState::default();s.enter();
        assert!(s.apply(AgentCommand::Filter(AgentFilter::Attention)));
        assert!(s.visible(TaskId::Supervisor));assert!(s.visible(TaskId::Tests));
        assert!(!s.visible(TaskId::Explore));assert!(!s.allowed(AgentCommand::Inspect(TaskId::Explore)));
        assert!(s.apply(AgentCommand::ToggleBranch(TaskId::Implement)));assert!(!s.visible(TaskId::Tests));
        assert!(s.apply(AgentCommand::ExpandAll));assert!(s.visible(TaskId::Tests));
    }
    #[test]
    fn inspection_is_read_only_and_back_restores_filter() {
        let mut s=AgentState::default();s.enter();
        assert!(s.apply(AgentCommand::Filter(AgentFilter::Terminal)));
        assert!(s.apply(AgentCommand::Inspect(TaskId::Research)));
        assert!(s.lines(Locale::En).iter().all(|l|l.command.is_none()));
        assert!(!s.apply(AgentCommand::Inspect(TaskId::Optional)));
        assert!(s.apply(AgentCommand::Back));assert_eq!(s.filter,AgentFilter::Terminal);
    }
    #[test]
    fn review_never_grants_or_changes_task_state() {
        let mut s=AgentState::default();s.enter();
        assert!(s.apply(AgentCommand::View(AgentView::Approvals)));
        assert!(!s.apply(AgentCommand::ConfirmReview));assert!(!s.apply(AgentCommand::ToggleReview(3)));
        for i in 0..3 {assert!(s.apply(AgentCommand::ToggleReview(i)));}
        assert!(s.apply(AgentCommand::ConfirmReview));assert!(s.reviewed());
        assert!(!s.apply(AgentCommand::ConfirmReview));assert_eq!(TaskId::Implement.state(),TaskState::WaitingApproval);
        assert!(s.lines(Locale::Es).iter().all(|l|l.command.is_none()));
    }
    #[test]
    fn incomplete_review_is_discarded_on_view_change() {
        let mut s=AgentState::default();s.enter();
        assert!(s.apply(AgentCommand::View(AgentView::Approvals)));assert!(s.apply(AgentCommand::ToggleReview(0)));
        s.dismiss_review();assert_eq!(s.review,0);assert!(!s.reviewed());
        assert!(s.apply(AgentCommand::View(AgentView::Resources)));
        assert!(s.lines(Locale::En).iter().all(|l|l.command.is_none()));
        assert!(s.lines(Locale::En).iter().any(|l|l.text.contains("VRAM") && l.text.contains("Unknown")));
    }
}
