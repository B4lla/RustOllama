//! Deterministic fixture explorer query and reveal.
//! Model remains the single owner and dispatcher; no new state or effects.
use super::*;

impl Model {
    pub fn explorer_token(&self)->Option<ExplorerToken>{
        (self.display.panel==Panel::Explorer && !self.workspace_active()).then_some(ExplorerToken{revision:self.explorer_revision})
    }
    pub fn explorer_draft(&self)->&str{&self.explorer_draft}
    pub fn explorer_filter(&self)->ExplorerFilter{
        self.explorer_plan.as_ref().map_or(ExplorerFilter::All,|p|p.filter)
    }
    pub(super) fn explorer_return_start(&self)->usize{
        if self.explorer_plan.is_some(){self.explorer_result_start}else{self.explorer_start}
    }
    pub fn explorer_status(&self)->String{
        if self.display.panel!=Panel::Explorer || self.workspace_active(){return String::new();}
        self.explorer_plan.as_ref().map_or_else(String::new,|p|{
            if p.filter==ExplorerFilter::Content{
                if self.display.loading{return self.text(Text::HistorySearching).into();}
                if let Some(r)=p.content.as_ref(){
                    return format!("{} {:?}: {} · {} {} · {} {} · {} {} · {} {}{}",
                        self.text(Text::ExplorerContent),p.query,r.total,self.text(Text::ExplorerRetainedHits),r.hits.len(),
                        self.text(Text::ExplorerChecked),r.checked,self.text(Text::ExplorerSkipped),r.skipped,
                        self.text(Text::ExplorerBytes),r.bytes,
                        if r.limited{format!(" · {}",self.text(Text::ExplorerPartial))}else{String::new()});
                }
                return self.text(Text::ChatSearchFailed).into();
            }
            format!("{}: {} · {} {:?}",self.text(Text::ExplorerCandidates),p.count(),self.text(Text::Find),p.query)
        })
    }
    pub(super) fn submit_explorer(&mut self,filter:ExplorerFilter)->bool{
        let Some(revision)=self.explorer_revision.checked_add(1) else{return false;};
        let plan=if self.explorer_draft.trim().is_empty() && filter==ExplorerFilter::All {None}
            else {
                let Ok(plan)=ExplorerPlan::build(&self.explorer_draft,filter,revision) else{return false;};
                Some(Arc::new(if filter==ExplorerFilter::Content{plan.with_buffers(self.tabs.content_snapshots())}else{plan}))
            };
        self.explorer_revision=revision;
        self.explorer_plan=plan;
        self.explorer_result_start=0;
        self.update_display(Panel::Explorer,self.explorer_return_start(),false);
        true
    }
    pub fn explorer_key(&mut self,token:ExplorerToken,key:Key<'_>)->bool{
        if self.explorer_token()!=Some(token){return false;}
        match key{
            Key::Insert(value)|Key::Paste(value)=>{
                if value.chars().any(char::is_control)||self.explorer_draft.len().saturating_add(value.len())>MAX_QUERY_BYTES{return false;}
                self.explorer_draft.push_str(value);
                true
            }
            Key::Backspace=>{
                if self.explorer_draft.is_empty(){return false;}
                let at=unicode::previous(&self.explorer_draft,self.explorer_draft.len());
                self.explorer_draft.truncate(at);true
            }
            Key::Enter=>self.submit_explorer(self.explorer_filter()),
            Key::Escape=>self.clear_explorer(),
            _=>false,
        }
    }
    pub(super) fn clear_explorer(&mut self)->bool{
        if self.explorer_plan.is_none() && self.explorer_draft.is_empty(){return false;}
        let Some(revision)=self.explorer_revision.checked_add(1) else{return false;};
        self.explorer_revision=revision;
        self.explorer_draft.clear();
        let had_plan=self.explorer_plan.take().is_some();
        self.explorer_result_start=0;
        if had_plan {self.update_display(Panel::Explorer,self.explorer_start,false);}
        true
    }
    pub fn explorer_filter_action(&self,filter:ExplorerFilter)->Option<Action>{
        let token=self.explorer_token()?;
        (self.explorer_filter()!=filter).then_some(Action::ExplorerFilter{revision:token.revision,filter})
    }
    pub fn explorer_clear_action(&self)->Option<Action>{
        let token=self.explorer_token()?;
        (self.explorer_plan.is_some()||!self.explorer_draft.is_empty()).then_some(Action::ExplorerClear{revision:token.revision})
    }
    pub fn explorer_edge_action(&self,last:bool)->Option<Action>{
        let token=self.explorer_token()?;
        if self.display.loading||self.display.error.is_some(){return None;}
        let target=if last{
            self.explorer_plan.as_ref().map_or_else(||(FOLDER_COUNT+self.expanded.iter().filter(|&&open|open).count()*FILES_PER_FOLDER-1)/PAGE_SIZE*PAGE_SIZE,|p|p.last_start())
        }else{0};
        (target!=self.display.start).then_some(Action::ExplorerEdge{revision:token.revision,start:self.display.start,last})
    }
    pub fn explorer_controls(&self)->Vec<ControlSpec>{
        if self.explorer_token().is_none(){return Vec::new();}
        let filter=self.explorer_filter();
        vec![
            ("explorer-all",Text::ExplorerAll,self.explorer_filter_action(ExplorerFilter::All),filter==ExplorerFilter::All),
            ("explorer-folders",Text::ExplorerFolders,self.explorer_filter_action(ExplorerFilter::Folders),filter==ExplorerFilter::Folders),
            ("explorer-files",Text::ExplorerFiles,self.explorer_filter_action(ExplorerFilter::Files),filter==ExplorerFilter::Files),
            ("explorer-content",Text::ExplorerContent,self.explorer_filter_action(ExplorerFilter::Content),filter==ExplorerFilter::Content),
            ("explorer-clear",Text::ClearFind,self.explorer_clear_action(),false),
            ("explorer-first",Text::ExplorerFirst,self.explorer_edge_action(false),false),
            ("explorer-last",Text::ExplorerLast,self.explorer_edge_action(true),false),
        ].into_iter().map(ControlSpec::from).collect()
    }
    pub(super) fn consume_explorer_landing(&mut self,start:usize)->usize{
        let Some((hit,query))=self.explorer_landing.take()else{return start;};
        if hit.source!=self.source{return start;}
        let result=self.tabs.get_mut(self.source).ok_or(EditError::Missing)
            .and_then(|tab|tab.land_content_hit(hit.line,hit.byte,&query));
        match result{
            Ok(())=>(hit.line-1)/PAGE_SIZE*PAGE_SIZE,
            Err(error)=>{self.notice=Some(Notice::EditRejected(error));start}
        }
    }
    pub fn reveal_source_action(&self)->Option<Action>{
        if self.display.panel!=Panel::Source||self.display.loading||self.display.error.is_some(){return None;}
        if !matches!(self.source,Source::File{..}){return None;}
        Some(Action::RevealSource{tab:self.tabs.get(self.source)?.token()})
    }
    pub(super) fn reveal_fixture_node(&mut self,folder:usize,file:Option<usize>)->Option<usize>{
        if folder>=FOLDER_COUNT||file.is_some_and(|n|n>=FILES_PER_FOLDER){return None;}
        let revision=self.explorer_revision.checked_add(1)?;
        self.explorer_revision=revision;
        self.explorer_plan=None;self.explorer_draft.clear();self.explorer_result_start=0;
        self.expanded[folder]=true;
        let anchor=folder+self.expanded[..folder].iter().filter(|&&open|open).count()*FILES_PER_FOLDER+file.map_or(0,|n|n+1);
        Some(anchor/PAGE_SIZE*PAGE_SIZE)
    }
    pub fn can_open_large_source(&self) -> bool {
        self.display.panel == Panel::Source && self.source != Source::Large && self.tabs.can_open(Source::Large)
    }

    pub(super) fn visible_action(&self, action: Action) -> bool {
        self.display.panel == Panel::Explorer && !self.workspace_active() && self.display.error.is_none()
            && self.display.rows.iter().any(|row| row.action == Some(action))
    }
}
