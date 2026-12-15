//! Synthetic panel projections, settings, and navigation.
//! Model remains the single owner and dispatcher; no new state or effects.
use super::*;

impl Model {
    pub fn audit_action(&self,command:AuditCommand)->Option<Action>{
        if self.display.panel!=Panel::Audit || self.display.loading || self.display.error.is_some(){return None;}
        self.audit.allowed(command,self.locale()).then_some(Action::Audit{revision:self.audit.revision,command})
    }
    pub fn audit_token(&self)->Option<AuditToken>{
        if self.display.panel!=Panel::Audit || self.display.loading || self.display.error.is_some(){return None;}
        self.audit.token()
    }
    pub fn audit_query(&self)->&str{self.audit.query()}
    pub fn audit_key(&mut self,token:AuditToken,key:Key<'_>)->bool{
        if self.audit_token()!=Some(token) || !self.audit.key(token,key){return false;}
        self.rebuild_audit();true
    }
    pub fn audit_copy_token(&self)->Option<AuditToken>{
        if self.display.panel!=Panel::Audit || self.display.loading || self.display.error.is_some(){return None;}
        let token=AuditToken{revision:self.audit.revision};
        self.audit.export(token,self.locale()).map(|_|token)
    }
    pub fn audit_export(&self,token:AuditToken)->Option<String>{
        if self.audit_copy_token()!=Some(token){return None;}
        self.audit.export(token,self.locale())
    }
    pub fn audit_controls(&self)->Vec<(&'static str,Text,Option<Action>,bool)>{
        if self.display.panel!=Panel::Audit{return Vec::new();}
        let mut controls=Vec::new();
        let mut add=|id,label,command,selected|controls.push((id,label,self.audit_action(command),selected));
        if self.audit.detail.is_some(){add("audit-back",Text::SettingsBack,AuditCommand::Back,false);}
        else{
            add("audit-all-runs",Text::AuditAllRuns,AuditCommand::Run(None),self.audit.run.is_none());
            for run in [AuditRun::Review,AuditRun::Checks]{add(run.id(),run.label(),AuditCommand::Run(Some(run)),self.audit.run==Some(run));}
            add("audit-all-kinds",Text::AuditAllKinds,AuditCommand::Kind(None),self.audit.kind.is_none());
            for kind in AuditKind::ALL{add(kind.id(),kind.label(),AuditCommand::Kind(Some(kind)),self.audit.kind==Some(kind));}
            add("audit-attention",Text::AgentAttention,AuditCommand::Attention,self.audit.attention);
            add("audit-reverse",Text::AuditReverse,AuditCommand::Reverse,self.audit.reverse);
            add("audit-prev",Text::Previous,AuditCommand::Previous,false);
            add("audit-next",Text::Next,AuditCommand::Next,false);
            add("audit-clear",Text::ClearFind,AuditCommand::ClearQuery,false);
        }
        controls
    }
    pub(super) fn rebuild_audit(&mut self){
        if self.display.panel!=Panel::Audit{return;}
        let rows=self.audit.lines(self.locale()).into_iter().enumerate().map(|(index,line)|Row{index,text:line.text,
            action:line.command.and_then(|command|self.audit_action(command)),diff:None,diff_pair:None,terminal:None,chat:None,code:None,fold_action:None}).collect();
        self.display.rows=std::sync::Arc::new(rows);
    }
    pub(super) fn observe_audit_change(&mut self){
        if self.display.panel==Panel::Audit{self.audit.locale_changed();self.rebuild_audit();}
    }
    // The active-panel toolbar is derived from exactly one existing producer.
    // Specialized editors, queries and clipboard actions stay in their adapters.
    pub(super) fn panel_control_source(panel:Panel)->Option<fn(&Model)->Vec<RawPanelControl>>{
        Some(match panel{
            Panel::Studio=>Self::studio_controls,
            Panel::Context=>Self::context_controls,
            Panel::Visual=>Self::visual_controls,
            Panel::Agents=>Self::agent_controls,
            Panel::Library=>Self::library_controls,
            Panel::Audit=>Self::audit_controls,
            Panel::Models=>Self::model_controls,
            Panel::Jobs=>Self::job_controls,
            Panel::Cluster=>Self::cluster_controls,
            Panel::Performance=>Self::performance_controls,
            Panel::Security=>Self::security_controls,
            Panel::Providers=>Self::provider_controls,
            Panel::Browser=>Self::browser_controls,
            _=>return None,
        })
    }
    pub fn has_active_panel_controls(&self)->bool{Self::panel_control_source(self.display.panel).is_some()}
    pub fn active_panel_controls(&self)->Vec<ControlSpec>{
        Self::panel_control_source(self.display.panel).map(|source|source(self).into_iter().map(ControlSpec::from).collect()).unwrap_or_default()
    }
    pub fn navigation_group(&self)->NavGroup {NavGroup::for_panel(self.display.panel)}
    pub fn navigation_groups(&self)->Vec<(NavGroup,bool)> {NavGroup::ALL.into_iter().map(|g|(g,g==self.navigation_group())).collect()}
    pub fn navigation_panels(&self)->Vec<(Panel,bool)> {self.navigation_group().panels().iter().map(|&p|(p,p==self.display.panel)).collect()}
    pub fn library_navigation_active(&self)->bool {self.display.panel==Panel::Library&&self.library.view==LibraryView::Navigation&&self.library.detail.is_none()}
    pub fn library_enter_action(&self,token:LibraryToken)->Option<Action>{
        if self.library_token()!=Some(token)||!self.library_navigation_active(){return None;}
        let panel=self.library.selected_panel(self.locale()).or_else(||self.library.unique_panel(self.locale()))?;
        self.library_action(LibraryCommand::Open(panel))
    }
    pub fn library_return_action(&self)->Option<Action>{
        if !self.library_navigation_active()||self.navigation_origin.is_none(){return None;}
        let token=self.library_token()?;
        Some(Action::ReturnNavigation{revision:token.revision})
    }
    pub fn library_escape_action(&self,token:LibraryToken)->Option<Action>{
        if self.library_token()!=Some(token)||!self.library.query().is_empty()
            ||self.library.selected_panel(self.locale()).is_some(){return None;}
        self.library_return_action()
    }
    pub fn library_focus_row(&self)->Option<usize>{
        if !self.library_navigation_active(){return None;}
        let panel=self.library.selected_panel(self.locale())?;
        let action=self.library_action(LibraryCommand::Open(panel))?;
        self.display.rows.iter().position(|r|r.action==Some(action))
    }
    pub fn library_action(&self,command:LibraryCommand)->Option<Action> {
        if self.display.panel!=Panel::Library || self.display.loading || self.display.error.is_some(){return None;}
        self.library.allowed(command,self.locale()).then_some(Action::Library{revision:self.library.revision,command})
    }
    pub fn library_token(&self)->Option<LibraryToken> {
        if self.display.panel!=Panel::Library || self.display.loading || self.display.error.is_some(){return None;}
        self.library.token()
    }
    pub fn library_query(&self)->&str {self.library.query()}
    pub fn library_key(&mut self,token:LibraryToken,key:Key<'_>)->bool {
        if self.library_token()!=Some(token) || !self.library.key(token,key){return false;}
        self.rebuild_library();true
    }
    pub fn library_controls(&self)->Vec<(&'static str,Text,Option<Action>,bool)> {
        if self.display.panel!=Panel::Library{return Vec::new();}
        let mut controls=Vec::new();
        let mut add=|id,label,command,selected|controls.push((id,label,self.library_action(command),selected));
        for view in LibraryView::ALL {add(view.id(),view.label(),LibraryCommand::View(view),self.library.view==view);}
        if let Some(detail)=self.library.detail {
            add("library-back",Text::SettingsBack,LibraryCommand::Back,false);
            add("library-favorite",Text::LibraryFavorite,LibraryCommand::Favorite,self.library.favorite(detail));
        } else {
            add("library-clear",Text::ClearFind,LibraryCommand::ClearQuery,false);
            if self.library.view!=LibraryView::Navigation {
                for filter in LibraryFilter::ALL {
                    if filter==LibraryFilter::Archived && self.library.view!=LibraryView::History {continue;}
                    add(filter.id(),filter.label(),LibraryCommand::Filter(filter),self.library.filter==filter);
                }
            }
            if self.library.view==LibraryView::History {
                add("library-all-projects",Text::LibraryAllProjects,LibraryCommand::ProjectScope(None),self.library.scope.is_none());
                for project in Project::ALL {add(project.id(),project.label(),LibraryCommand::ProjectScope(Some(project)),self.library.scope==Some(project));}
            }
        }
        if let Some(action)=self.library_return_action(){controls.push(("library-return",Text::NavReturn,Some(action),false));}
        controls
    }
    pub(super) fn rebuild_library(&mut self) {
        if self.display.panel!=Panel::Library{return;}
        let rows=self.library.lines(self.locale()).into_iter().enumerate().map(|(index,line)|Row{index,text:line.text,
            action:line.command.and_then(|command|self.library_action(command)),diff:None,diff_pair:None,terminal:None,chat:None,code:None,fold_action:None}).collect();
        self.display.rows=std::sync::Arc::new(rows);
    }
    pub(super) fn observe_library_change(&mut self) {
        if self.display.panel==Panel::Library {let _=self.library.advance();self.rebuild_library();}
    }
    pub fn browser_action(&self,command:BrowserCommand)->Option<Action> {
        if self.display.panel!=Panel::Browser || self.display.loading || self.display.error.is_some(){return None;}
        self.browser.allowed(command).then_some(Action::Browser{revision:self.browser.revision,command})
    }
    pub fn browser_controls(&self)->Vec<(&'static str,Text,Option<Action>,bool)> {
        if self.display.panel!=Panel::Browser{return Vec::new();}
        self.browser.controls().into_iter().map(|(id,label,command,selected)|(id,label,self.browser_action(command),selected)).collect()
    }
    pub(super) fn rebuild_browser(&mut self) {
        if self.display.panel!=Panel::Browser{return;}
        let rows=self.browser.lines(self.locale()).into_iter().enumerate().map(|(index,line)|Row{index,text:line.0,action:line.1.and_then(|command|self.browser_action(command)),diff:None,diff_pair:None,terminal:None,chat:None,code:None,fold_action:None}).collect();
        self.display.rows=std::sync::Arc::new(rows);
    }
    pub(super) fn observe_browser_change(&mut self) {
        if self.display.panel==Panel::Browser {self.browser.enter();self.rebuild_browser();}
    }
    pub fn provider_action(&self,command:ProviderCommand)->Option<Action> {
        #[cfg(all(target_os="linux",feature="diagnostic-ipc"))]
        if self.claude_runtime.configured()||self.codex_runtime.configured(){return None;}
        if self.service_review.live_provider_panel(Panel::Providers)||self.display.panel!=Panel::Providers || self.display.loading || self.display.error.is_some(){return None;}
        self.providers.allowed(command).then_some(Action::Providers{revision:self.providers.revision,command})
    }
    pub fn provider_controls(&self)->Vec<(&'static str,Text,Option<Action>,bool)> {
        #[cfg(all(target_os="linux",feature="diagnostic-ipc"))]
        if self.claude_runtime.configured()||self.codex_runtime.configured(){return Vec::new();}
        if self.display.panel!=Panel::Providers||self.service_review.live_provider_panel(Panel::Providers){return Vec::new();}
        self.providers.controls().into_iter().map(|(id,label,command,selected)|(id,label,self.provider_action(command),selected)).collect()
    }
    pub(super) fn rebuild_providers(&mut self) {
        if self.display.panel!=Panel::Providers{return;}
        #[cfg(all(target_os="linux",feature="diagnostic-ipc"))]
        if self.claude_runtime.configured()||self.codex_runtime.configured(){self.display.rows=std::sync::Arc::new(Vec::new());return;}
        if self.service_review.live_provider_panel(Panel::Providers){self.display.rows=std::sync::Arc::new(Vec::new());return;}
        let rows=self.providers.lines(self.locale()).into_iter().enumerate().map(|(index,line)|Row{index,text:line.0,action:line.1.and_then(|command|self.provider_action(command)),diff:None,diff_pair:None,terminal:None,chat:None,code:None,fold_action:None}).collect();
        self.display.rows=std::sync::Arc::new(rows);
    }
    pub(super) fn observe_providers_change(&mut self) {
        if self.display.panel==Panel::Providers {self.providers.enter();self.rebuild_providers();}
    }
    pub fn security_action(&self,command:SecurityCommand)->Option<Action> {
        if self.display.panel!=Panel::Security || self.display.loading || self.display.error.is_some(){return None;}
        self.security.allowed(command).then_some(Action::Security{revision:self.security.revision,command})
    }
    pub fn security_controls(&self)->Vec<(&'static str,Text,Option<Action>,bool)> {
        if self.display.panel!=Panel::Security{return Vec::new();}
        self.security.controls().into_iter().map(|(id,label,command,selected)|(id,label,self.security_action(command),selected)).collect()
    }
    pub(super) fn rebuild_security(&mut self) {
        if self.display.panel!=Panel::Security{return;}
        let rows=self.security.lines(self.locale()).into_iter().enumerate().map(|(index,line)|Row{index,text:line.0,action:line.1.and_then(|command|self.security_action(command)),diff:None,diff_pair:None,terminal:None,chat:None,code:None,fold_action:None}).collect();
        self.display.rows=std::sync::Arc::new(rows);
    }
    pub(super) fn observe_security_change(&mut self) {
        if self.display.panel==Panel::Security {self.security.enter();self.rebuild_security();}
    }
    pub fn performance_action(&self,command:PerformanceCommand)->Option<Action> {
        if self.display.panel!=Panel::Performance || self.display.loading || self.display.error.is_some(){return None;}
        self.performance.allowed(command).then_some(Action::Performance{revision:self.performance.revision,command})
    }
    pub fn performance_controls(&self)->Vec<(&'static str,Text,Option<Action>,bool)> {
        if self.display.panel!=Panel::Performance{return Vec::new();}
        self.performance.controls().into_iter().map(|(id,label,command,selected)|(id,label,self.performance_action(command),selected)).collect()
    }
    pub(super) fn rebuild_performance(&mut self) {
        if self.display.panel!=Panel::Performance{return;}
        let rows=self.performance.lines(self.locale()).into_iter().enumerate().map(|(index,line)|Row{index,text:line.0,action:line.1.and_then(|command|self.performance_action(command)),diff:None,diff_pair:None,terminal:None,chat:None,code:None,fold_action:None}).collect();
        self.display.rows=std::sync::Arc::new(rows);
    }
    pub(super) fn observe_performance_change(&mut self) {
        if self.display.panel==Panel::Performance {self.performance.enter();self.rebuild_performance();}
    }
    pub fn cluster_action(&self,command:ClusterCommand)->Option<Action> {
        if self.display.panel!=Panel::Cluster || self.display.loading || self.display.error.is_some(){return None;}
        self.cluster.allowed(command).then_some(Action::Cluster{revision:self.cluster.revision,command})
    }
    pub fn cluster_controls(&self)->Vec<(&'static str,Text,Option<Action>,bool)> {
        if self.display.panel!=Panel::Cluster{return Vec::new();}
        self.cluster.controls().into_iter().map(|(id,label,command,selected)|(id,label,self.cluster_action(command),selected)).collect()
    }
    pub(super) fn rebuild_cluster(&mut self) {
        if self.display.panel!=Panel::Cluster{return;}
        let rows=self.cluster.lines(self.locale()).into_iter().enumerate().map(|(index,line)|Row{index,text:line.0,action:line.1.and_then(|command|self.cluster_action(command)),diff:None,diff_pair:None,terminal:None,chat:None,code:None,fold_action:None}).collect();
        self.display.rows=std::sync::Arc::new(rows);
    }
    pub(super) fn observe_cluster_change(&mut self) {
        if self.display.panel==Panel::Cluster {self.cluster.enter();self.rebuild_cluster();}
    }
    pub fn job_action(&self,command:JobCommand)->Option<Action> {
        if self.display.panel!=Panel::Jobs || self.display.loading || self.display.error.is_some(){return None;}
        self.jobs.allowed(command).then_some(Action::Jobs{revision:self.jobs.revision,command})
    }
    pub fn job_controls(&self)->Vec<(&'static str,Text,Option<Action>,bool)> {
        if self.display.panel!=Panel::Jobs{return Vec::new();}
        self.jobs.controls().into_iter().map(|(id,label,command,selected)|(id,label,self.job_action(command),selected)).collect()
    }
    pub(super) fn rebuild_jobs(&mut self) {
        if self.display.panel!=Panel::Jobs{return;}
        let rows=self.jobs.lines(self.locale()).into_iter().enumerate().map(|(index,line)|Row{index,text:line.0,action:line.1.and_then(|command|self.job_action(command)),diff:None,diff_pair:None,terminal:None,chat:None,code:None,fold_action:None}).collect();
        self.display.rows=std::sync::Arc::new(rows);
    }
    pub(super) fn observe_jobs_change(&mut self) {
        if self.display.panel==Panel::Jobs {self.jobs.enter();self.rebuild_jobs();}
    }
    pub fn model_action(&self,command:ModelCommand)->Option<Action> {
        if self.display.panel!=Panel::Models || self.display.loading || self.display.error.is_some(){return None;}
        self.models.allowed(command).then_some(Action::Models{revision:self.models.revision,command})
    }
    pub fn model_controls(&self)->Vec<(&'static str,Text,Option<Action>,bool)> {
        if self.display.panel!=Panel::Models{return Vec::new();}
        self.models.controls().into_iter().map(|(id,label,command,selected)|(id,label,self.model_action(command),selected)).collect()
    }
    pub(super) fn rebuild_models(&mut self) {
        if self.display.panel!=Panel::Models{return;}
        let rows=self.models.lines(self.locale()).into_iter().enumerate().map(|(index,line)|Row{index,text:line.0,action:line.1.and_then(|command|self.model_action(command)),diff:None,diff_pair:None,terminal:None,chat:None,code:None,fold_action:None}).collect();
        self.display.rows=std::sync::Arc::new(rows);
    }
    pub(super) fn observe_models_change(&mut self) {
        if self.display.panel==Panel::Models {self.models.enter();self.rebuild_models();}
    }
    pub fn agent_action(&self,command:AgentCommand)->Option<Action> {
        if self.display.panel!=Panel::Agents || self.display.loading || self.display.error.is_some(){return None;}
        self.agents.allowed(command).then_some(Action::Agents{revision:self.agents.revision,command})
    }
    pub fn agent_controls(&self)->Vec<(&'static str,Text,Option<Action>,bool)> {
        if self.display.panel!=Panel::Agents {return Vec::new();}
        let mut controls=Vec::new();
        let mut add=|id,label,command,selected|controls.push((id,label,self.agent_action(command),selected));
        for view in AgentView::ALL {add(view.id(),view.label(),AgentCommand::View(view),self.agents.view==view);}
        match self.agents.view {
            AgentView::Tasks if self.agents.detail.is_none()=>{
                for filter in AgentFilter::ALL {add(filter.id(),filter.label(),AgentCommand::Filter(filter),self.agents.filter==filter);}
                add("agent-expand",Text::AgentExpand,AgentCommand::ExpandAll,false);
                add("agent-collapse",Text::AgentCollapse,AgentCommand::CollapseAll,false);
            }
            AgentView::Tasks=>add("agent-back",Text::SettingsBack,AgentCommand::Back,false),
            AgentView::Approvals if !self.agents.reviewed()=>add("agent-confirm-review",Text::AgentConfirmReview,AgentCommand::ConfirmReview,false),
            _=>{}
        }
        controls
    }
    pub(super) fn rebuild_agents(&mut self) {
        if self.display.panel!=Panel::Agents {return;}
        let rows=self.agents.lines(self.locale()).into_iter().enumerate().map(|(index,line)|Row {index,text:line.text,
            action:line.command.and_then(|command|self.agent_action(command)),diff:None,diff_pair:None,terminal:None,chat:None,code:None,fold_action:None}).collect();
        self.display.rows=std::sync::Arc::new(rows);
    }
    pub(super) fn observe_agents_change(&mut self) {
        if self.display.panel==Panel::Agents {let _=self.agents.advance();self.rebuild_agents();}
    }
    pub fn open_visual_action(&self)->Option<Action> {
        let token=self.composer_token()?;
        (!self.composer.confirming() && self.visual.revision!=u64::MAX).then_some(Action::OpenVisual(token))
    }
    pub fn visual_action(&self,command:VisualCommand)->Option<Action> {
        if self.display.panel!=Panel::Visual || self.display.loading || self.display.error.is_some() {return None;}
        self.visual.allowed(command).then_some(Action::Visual {revision:self.visual.revision,command})
    }
    pub fn visual_lines(&self)->&[VisualLine] {if self.display.panel==Panel::Visual {&self.visual_lines}else{&[]}}
    pub fn visual_controls(&self)->Vec<(&'static str,Text,Option<Action>,bool)> {
        if self.display.panel!=Panel::Visual {return Vec::new();}
        let mut controls=Vec::new();
        let mut add=|id,label,command,selected|controls.push((id,label,self.visual_action(command),selected));
        for sample in VisualSample::ALL {add(sample.id(),sample.label(),VisualCommand::Sample(sample),self.visual.sample==sample);}
        add("visual-fallback",Text::VisualFallback,VisualCommand::Fallback,self.visual.fallback);
        if self.visual.sample==VisualSample::Data && !self.visual.fallback {
            add("visual-table",Text::VisualTable,VisualCommand::Table,self.visual.table);
            for (id,sort) in [("visual-original",VisualSort::Original),("visual-ascending",VisualSort::Ascending),("visual-descending",VisualSort::Descending)] {
                add(id,sort.label(),VisualCommand::Sort(sort),self.visual.sort==sort);
            }
        }
        if self.visual.sample==VisualSample::Question && self.visual.question==QuestionState::Pending && !self.visual.fallback {
            add("visual-submit",Text::VisualSubmit,VisualCommand::Submit,false);
            add("visual-cancel",Text::ComposeCancel,VisualCommand::Cancel,false);
        }
        controls
    }
    pub(super) fn rebuild_visual(&mut self) {
        if self.display.panel!=Panel::Visual {return;}
        let lines=self.visual.lines(self.locale());
        let rows=lines.iter().enumerate().map(|(index,line)|Row {index,text:line.text(),
            action:line.command.and_then(|command|self.visual_action(command)),diff:None,diff_pair:None,terminal:None,chat:None,code:None,fold_action:None}).collect();
        self.visual_lines=lines;
        self.display.rows=std::sync::Arc::new(rows);
    }
    pub(super) fn observe_visual_change(&mut self) {
        if self.display.panel==Panel::Visual {let _=self.visual.advance();self.rebuild_visual();}
    }
    pub fn open_context_action(&self)->Option<Action> {
        let token=self.composer_token()?;
        (!self.composer.confirming() && self.context_generation!=u64::MAX).then_some(Action::OpenContext(token))
    }
    pub fn context_token(&self)->Option<ContextToken> {
        if self.display.panel!=Panel::Context || self.display.loading || self.display.error.is_some() || self.context_generation==u64::MAX {return None;}
        Some(ContextToken {generation:self.context_generation,revision:self.composer.revision()})
    }
    pub fn context_action(&self,command:ContextCommand)->Option<Action> {
        let token=self.context_token()?;
        self.composer.context_can(command).then_some(Action::Context {token,command})
    }
    pub fn context_controls(&self)->Vec<(&'static str,Text,Option<Action>,bool)> {
        if self.display.panel!=Panel::Context {return Vec::new();}
        let mut result=Vec::new();
        let mut add=|id,label,command,selected|result.push((id,label,self.context_action(command),selected));
        for (id,pin_id,item,pin_label) in [
            ("context-source","context-pin-source",ContextRef::Source,Text::ContextPinSource),
            ("context-changes","context-pin-changes",ContextRef::Changes,Text::ContextPinChanges),
            ("context-terminal","context-pin-terminal",ContextRef::Terminal,Text::ContextPinTerminal),
        ] {
            add(id,item.label(),ContextCommand::ToggleReference(item),self.composer.has_context(item));
            add(pin_id,pin_label,ContextCommand::TogglePin(item),self.composer.context_pinned(item));
        }
        for policy in CompactPolicy::ALL {add(policy.id(),policy.label(),ContextCommand::Policy(policy),self.composer.context_policy()==policy);}
        for (id,label,command) in [
            ("context-preview",Text::ContextPreview,ContextCommand::Preview),("context-apply",Text::ContextApply,ContextCommand::Apply),
            ("context-cancel",Text::ComposeCancel,ContextCommand::Cancel),("context-undo",Text::ContextUndo,ContextCommand::Undo),
        ] {
            if self.context_action(command).is_some() {add(id,label,command,false);}
        }
        result
    }
    pub fn context_summary(&self)->String {
        format!("{}: {} {} · {}: {} · {}: {}",self.text(Text::ComposeTitle),self.composer.body_text().len(),self.text(Text::Bytes),
            self.text(Text::ContextReferences),self.composer.context_count(),self.text(Text::ContextTokens),self.text(Text::ContextUnknown))
    }
    pub(super) fn rebuild_context(&mut self) {
        if self.display.panel!=Panel::Context {return;}
        let mut rows=Vec::new();
        let mut add=|text:String|rows.push(Row {index:rows.len(),text,action:None,diff:None,diff_pair:None,terminal:None,chat:None,code:None,fold_action:None});
        add(self.text(Text::ContextNotice).into());
        add(format!("{}: {}",self.text(Text::ComposeRoute),self.text(self.composer.route().label())));
        add(self.context_summary());
        add(format!("{} · {}",self.text(Text::ContextProtected),self.text(Text::ContextUnknown)));
        add(format!("{} · {}",self.text(Text::ContextHistory),self.text(Text::ContextUnknown)));
        for item in ContextRef::ALL {
            let state=if self.composer.context_pinned(item){Text::ContextPinned}else if self.composer.has_context(item){Text::ContextIncluded}else{Text::ContextExcluded};
            add(format!("{} · {} · {}: {}",self.text(item.label()),self.text(state),self.text(Text::ContextTokens),self.text(Text::ContextUnknown)));
        }
        add(self.toolset_status());
        add(format!("{} · {}: {}",self.text(Text::ContextMemory),self.text(Text::ContextTokens),self.text(Text::ContextUnknown)));
        add(format!("{} / {} / {}: {}",self.text(Text::ContextWindow),self.text(Text::ContextReserve),self.text(Text::ContextUsage),self.text(Text::ContextUnknown)));
        add(format!("{}: {} · {}: {}",self.text(Text::ContextRequestedPolicy),self.text(self.composer.context_policy().label()),self.text(Text::ContextAppliedPolicy),self.text(Text::ContextUnknown)));
        add(self.text(Text::ContextThresholdWarning).into());
        if let Some(remove)=self.composer.context_preview() {
            add(format!("{}: {} → {}",self.text(Text::ContextReferences),self.composer.context_count(),self.composer.context_count()-remove.count_ones()));
            for item in ContextRef::ALL {if remove & item.bit()!=0 {add(format!("{}: {}",self.text(Text::ContextWillExclude),self.text(item.label())));}}
            add(self.text(Text::ContextPreviewWarning).into());
        } else {
            add(format!("{}: {}",self.text(Text::ContextEligible),self.composer.context_eligible().count_ones()));
        }
        self.display.rows=std::sync::Arc::new(rows);
    }
    pub(super) fn observe_context_change(&mut self) {
        if self.display.panel==Panel::Context {
            self.composer.dismiss_context_preview();
            self.context_generation=self.context_generation.saturating_add(1);
            self.rebuild_context();
        }
    }
    pub fn open_toolset_action(&self)->Option<Action> {
        let token=self.composer_token()?;
        (!self.composer.confirming() && self.studio.revision<u64::MAX-1).then_some(Action::OpenToolset(token))
    }
    pub fn studio_section(&self)->StudioSection {self.studio.section}
    pub fn studio_detail(&self)->Option<StudioItem> {self.studio.detail}
    pub fn studio_action(&self,command:StudioCommand)->Option<Action> {
        if self.display.panel!=Panel::Studio || self.display.loading || self.display.error.is_some() {return None;}
        self.studio.allowed(command,&self.composer).then_some(Action::Studio {revision:self.studio.revision,command})
    }
    pub(super) fn apply_studio(&mut self,revision:u64,command:StudioCommand)->bool {
        if self.studio_action(command)!=Some(Action::Studio {revision,command}) {return false;}
        if !self.studio.apply(command,&mut self.composer) {return false;}
        self.rebuild_studio();true
    }
    pub fn studio_token(&self)->Option<StudioToken> {
        if self.display.panel!=Panel::Studio || self.display.loading || self.display.error.is_some() {return None;}
        self.studio.edit_token()
    }
    pub fn studio_excerpt(&self)->String {self.studio.body_excerpt()}
    pub fn studio_selected_text(&self,token:StudioToken)->Option<String> {
        if self.studio_token()!=Some(token) {return None;}
        self.studio.selected_text(token)
    }
    pub fn studio_portable(&self,token:StudioToken)->Option<String> {
        if self.studio_token()!=Some(token) {return None;}
        self.studio.portable(token)
    }
    pub fn studio_key(&mut self,token:StudioToken,key:Key<'_>)->bool {
        if self.studio_token()!=Some(token) || !self.studio.key(token,key) {return false;}
        self.rebuild_studio();true
    }
    pub fn requested_exposure(&self,item:StudioItem)->Exposure {self.composer.exposure(item)}
    pub fn toolset_status(&self)->String {self.composer.toolset_status(self.locale())}
    pub fn studio_controls(&self)->Vec<(&'static str,Text,Option<Action>,bool)> {
        if self.display.panel!=Panel::Studio {return Vec::new();}
        let mut controls=Vec::new();
        let mut add=|id,label,command,selected| controls.push((id,label,self.studio_action(command),selected));
        for section in StudioSection::ALL {
            add(section.id(),section.label(),StudioCommand::Section(section),self.studio.section==section);
        }
        if let Some(item)=self.studio.detail {
            add("studio-back",Text::SettingsBack,StudioCommand::Back,false);
            if self.studio.section==StudioSection::Toolset {
                for (id,mode) in [("studio-off",Exposure::Off),("studio-lazy",Exposure::OnDemand),("studio-always",Exposure::Always)] {
                    add(id,mode.label(item),StudioCommand::Mode(item,mode),self.requested_exposure(item)==mode);
                }
            }
            if self.studio.reverting {
                add("studio-revert-confirm",Text::StudioConfirmRevert,StudioCommand::ConfirmRevert,false);
                add("studio-revert-cancel",Text::ComposeCancel,StudioCommand::CancelRevert,false);
            } else if self.studio.section==StudioSection::Skills && self.studio.dirty(item) {
                add("studio-revert",Text::StudioRevert,StudioCommand::RequestRevert,false);
            }
        } else {
            for &item in self.studio.section.items() {add(item.id(),item.label(),StudioCommand::Inspect(item),false);}
        }
        controls
    }
    pub(super) fn rebuild_studio(&mut self) {
        if self.display.panel!=Panel::Studio {return;}
        let mut rows=Vec::new();
        let mut add=|text:String|rows.push(Row {index:rows.len(),text,action:None,diff:None,diff_pair:None,terminal:None,chat:None,code:None,fold_action:None});
        add(self.text(Text::StudioNotice).into());
        if let Some(item)=self.studio.detail {
            add(format!("{} · {}",self.text(item.label()),self.text(if item.is_skill(){Text::StudioFixture}else{Text::SettingsNotConnected})));
            add(self.text(item.detail()).into());
            if item.is_skill() && self.studio.section==StudioSection::Skills {
                add(format!("SKILL.md · {} · {}",item.id(),self.text(if self.studio.dirty(item){Text::Modified}else{Text::Unmodified})));
                add(self.text(if self.studio.reverting {Text::StudioRevertQuestion}else{Text::StudioBodyOnly}).into());
            }
            if self.studio.section==StudioSection::Toolset {
                add(format!("{}: {}",self.text(Text::StudioRequested),self.text(self.requested_exposure(item).label(item))));
                add(self.text(Text::StudioNoEffective).into());
            }
        } else {
            for &item in self.studio.section.items() {
                let status=if self.studio.section==StudioSection::Toolset {self.requested_exposure(item).label(item)}
                    else if item.is_skill(){if self.studio.dirty(item){Text::Modified}else{Text::StudioFixture}}
                    else {Text::SettingsNotConnected};
                add(format!("{} · {}",self.text(item.label()),self.text(status)));
            }
        }
        add(self.toolset_status());
        self.display.rows=std::sync::Arc::new(rows);
    }
    pub(super) fn observe_studio_change(&mut self) {
        if self.display.panel==Panel::Studio {let _=self.studio.advance();self.rebuild_studio();}
    }
    pub fn settings_section(&self) -> SettingsSection { self.settings.section }
    pub fn settings_detail(&self) -> Option<CatalogEntry> { self.settings.detail }
    pub fn settings_action(&self, command: SettingsCommand) -> Option<Action> {
        if self.display.panel!=Panel::Settings || self.display.loading || self.display.error.is_some()
            || self.settings.revision==u64::MAX { return None; }
        let appearance=self.settings.section==SettingsSection::Appearance && self.settings.detail.is_none();
        let sessions=self.settings.section==SettingsSection::Sessions;
        let enabled=match command {
            SettingsCommand::ChatMode(mode)=>appearance&&self.chat_mode!=mode,
            SettingsCommand::ResetAppearance=>appearance&&(self.preferences!=Preferences::default()||self.layout!=LayoutPrefs::default()||self.chat_mode!=ChatMode::default()),
            SettingsCommand::ScanSessions=>sessions&&self.session.is_some(),
            SettingsCommand::PreviewSession(slot)=>sessions&&self.settings.checkpoint_preview.is_none()&&
                self.settings.checkpoints.as_ref().is_some_and(|entries|entries.iter().any(|e|e.slot==slot&&e.state.is_some())),
            SettingsCommand::Theme(theme)=>appearance && self.preferences.theme!=theme,
            SettingsCommand::Locale(locale)=>appearance && self.preferences.locale!=locale,
            SettingsCommand::Layout(command)=>appearance && matches!(command,LayoutCommand::ToggleNavigation|LayoutCommand::ToggleContext|
                LayoutCommand::NavNarrower|LayoutCommand::NavWider|LayoutCommand::ContextNarrower|LayoutCommand::ContextWider|LayoutCommand::PrimarySmaller|LayoutCommand::PrimaryLarger|LayoutCommand::Reset)
                && self.layout.adjusted(command)!=self.layout,
            _=>self.settings.navigation_allowed(command),
        };
        enabled.then_some(Action::Settings { revision:self.settings.revision,command })
    }
    pub(super) fn apply_settings(&mut self, revision: u64, command: SettingsCommand) -> bool {
        if self.settings_action(command)!=Some(Action::Settings { revision,command }) { return false; }
        match command {
            SettingsCommand::ChatMode(mode)=>{if !self.settings.advance(){return false;}self.chat_mode=mode;}
            SettingsCommand::ResetAppearance=>{
                if !self.settings.advance(){return false;}
                self.preferences=Preferences::default();self.layout=LayoutPrefs::default();self.chat_mode=ChatMode::default();
            }
            SettingsCommand::ScanSessions=>{
                if !self.settings.advance(){return false;}
                let Some(store)=self.session.as_ref()else{return false;};
                self.settings.clear_checkpoints();
                match store.catalog(){
                    Ok(entries)=>self.settings.checkpoints=Some(entries),
                    Err(_)=>self.settings.checkpoint_failed=true,
                }
            }
            SettingsCommand::PreviewSession(slot)=>{
                if !self.settings.advance(){return false;}
                self.settings.checkpoint_preview=Some(slot);
            }
            SettingsCommand::Theme(theme)=>{ if !self.settings.advance() { return false; } self.preferences.theme=theme; }
            SettingsCommand::Locale(locale)=>{ if !self.settings.advance() { return false; } self.preferences.locale=locale; }
            SettingsCommand::Layout(command)=>{ if !self.settings.advance() { return false; } self.layout=self.layout.adjusted(command); }
            _=>if !self.settings.navigate(command) { return false; },
        }
        self.rebuild_settings();
        true
    }
    pub fn settings_sections(&self)->Vec<ControlSpec>{
        if self.display.panel!=Panel::Settings{return Vec::new();}
        SettingsSection::ALL.into_iter().map(|section|ControlSpec{
            id:section.id(),label:section.label(),action:self.settings_action(SettingsCommand::Section(section)),
            selected:self.settings.section==section
        }).collect()
    }
    pub fn settings_controls(&self)->Vec<ControlSpec>{
        if self.display.panel!=Panel::Settings{return Vec::new();}
        let mut raw:Vec<RawPanelControl>=Vec::new();
        if self.settings.section==SettingsSection::Appearance{
            for (id,label,command,selected) in [
                ("settings-light",Text::Light,SettingsCommand::Theme(Theme::Light),self.preferences.theme==Theme::Light),
                ("settings-dark",Text::Dark,SettingsCommand::Theme(Theme::Dark),self.preferences.theme==Theme::Dark),
                ("settings-en",Text::English,SettingsCommand::Locale(Locale::En),self.locale()==Locale::En),
                ("settings-es",Text::Spanish,SettingsCommand::Locale(Locale::Es),self.locale()==Locale::Es),
                ("settings-rendered",Text::ChatRendered,SettingsCommand::ChatMode(ChatMode::Rendered),self.chat_mode==ChatMode::Rendered),
                ("settings-source",Text::ChatSource,SettingsCommand::ChatMode(ChatMode::Source),self.chat_mode==ChatMode::Source),
            ]{raw.push((id,label,self.settings_action(command),selected));}
            for (id,label,command) in LAYOUT_CONTROLS{
                raw.push((id,label,self.settings_action(SettingsCommand::Layout(command)),false));
            }
            raw.push(("settings-reset-appearance",Text::SettingsResetAppearance,self.settings_action(SettingsCommand::ResetAppearance),false));
        }else if self.settings.section==SettingsSection::Sessions{
            raw.push(("settings-scan-checkpoints",Text::SessionScan,self.settings_action(SettingsCommand::ScanSessions),false));
        }
        if let Some(action)=self.settings_action(SettingsCommand::Back){raw.push(("settings-back",Text::SettingsBack,Some(action),false));}
        raw.into_iter().map(ControlSpec::from).collect()
    }
    pub(super) fn rebuild_settings(&mut self) {
        if self.display.panel!=Panel::Settings { return; }
        let mut rows=Vec::new();
        let mut add=|text:String,action:Option<Action>| {
            rows.push(Row { index:rows.len(),text,action,diff:None,diff_pair:None,terminal:None,chat:None,code:None,fold_action:None });
        };
        let section=self.settings.section;
        if let Some(entry)=self.settings.detail {
            add(format!("{} · {}",self.text(entry.title()),self.text(entry.status().label())),None);
            add(self.text(entry.detail()).into(),None);
            add(format!("{}: {}",self.text(Text::SettingsGate),entry.gate()),None);
            add(self.text(Text::SettingsNoAuthority).into(),None);
        } else if section==SettingsSection::Sessions{
            add(self.text(Text::SessionHistoryNotice).into(),None);
            add(self.session_status().into(),None);
            if self.session.is_none(){add(self.text(Text::SessionDisabled).into(),None);}
            else if self.settings.checkpoint_failed{add(self.text(Text::SessionScanFailed).into(),None);}
            else if let Some(entries)=self.settings.checkpoints.as_ref(){
                if let Some(slot)=self.settings.checkpoint_preview{
                    if let Some(state)=entries.iter().find(|e|e.slot==slot).and_then(|e|e.state.as_ref()){
                        add(format!("{} {slot:02}",self.text(Text::SessionSlot)),None);
                        add(format!("{}: {}",self.text(Text::SettingsTheme),self.text(if state.preferences.theme==Theme::Dark{Text::Dark}else{Text::Light})),None);
                        add(format!("{}: {}",self.text(Text::SettingsLanguage),self.text(if state.preferences.locale==Locale::Es{Text::Spanish}else{Text::English})),None);
                        add(format!("{} · {}",self.locale().panel(state.panel),self.text(if state.chat_mode==ChatMode::Source{Text::ChatSource}else{Text::ChatRendered})),None);
                        add(format!("{}: {} · {}: {}",self.text(Text::SessionTabs),state.tabs.len(),self.text(Text::ExplorerFolders),state.expanded.len()),None);
                        if let Some(w)=state.window{add(format!("{} × {}",w.width,w.height),None);}
                        add(format!("--session-slot {slot}"),None);
                    }
                }else if entries.is_empty(){add(self.text(Text::SessionNoCheckpoints).into(),None);}
                else{
                    for entry in entries{
                        let text=match &entry.state{
                            Some(state)=>format!("{} {:02} · {} · {}: {}",self.text(Text::SessionSlot),entry.slot,self.locale().panel(state.panel),self.text(Text::SessionTabs),state.tabs.len()),
                            None=>format!("{} {:02} · {}",self.text(Text::SessionSlot),entry.slot,self.text(Text::SessionInvalid)),
                        };
                        add(text,self.settings_action(SettingsCommand::PreviewSession(entry.slot)));
                    }
                }
            }else{add(self.text(Text::SessionScanHint).into(),None);}
        } else if section==SettingsSection::Appearance {
            add(format!("{}: {}",self.text(Text::SettingsTheme),self.text(if self.preferences.theme==Theme::Light {Text::Light} else {Text::Dark})),None);
            add(format!("{}: {}",self.text(Text::SettingsLanguage),self.text(if self.preferences.locale==Locale::En {Text::English} else {Text::Spanish})),None);
            add(self.layout_status(),None);
            add(self.text(Text::SettingsAppearanceDetail).into(),None);
            add(self.session_status().into(),None);
        } else {
            add(self.text(Text::SettingsCatalogNotice).into(),None);
            for &entry in section.entries() {
                let action=self.settings_action(SettingsCommand::Inspect(entry));
                add(format!("{} · {}",self.text(entry.title()),self.text(entry.status().label())),action);
            }
        }
        self.display.rows=std::sync::Arc::new(rows);
    }
    pub(super) fn observe_settings_change(&mut self) {
        if self.display.panel==Panel::Settings {
            let _=self.settings.advance();
            self.rebuild_settings();
        }
    }
}
