//! Bounded path/content search of deterministic fixtures, never arbitrary trees.
//! Path results validate only visible metadata; content results are explicitly sampled snapshots.
use std::{io::{self,Read}, path::Path, sync::{Arc,atomic::AtomicBool}};
use crate::{Action, Row, PAGE_SIZE, FOLDER_COUNT, FILES_PER_FOLDER, MAX_QUERY_BYTES,
    fixture_folder, invalid, chat_index::check_cancel, Source, MAX_BUFFER_BYTES, editor::{classify,Loaded},regular_file,source_path};

#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash,Default)]
pub enum ExplorerFilter { #[default] All, Folders, Files, Content }
#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash)]
pub struct ExplorerToken { pub revision:u64 }
#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash)]
pub enum ExplorerNode { Folder(usize), File(usize,usize) }
impl ExplorerNode {
    fn id(self)->usize {
        match self { Self::Folder(f)=>f*(FILES_PER_FOLDER+1), Self::File(f,n)=>f*(FILES_PER_FOLDER+1)+n+1 }
    }
}
pub const MAX_CONTENT_SCAN_BYTES:usize=16*1024*1024;
pub const MAX_CONTENT_RESULTS:usize=1024;
#[derive(Clone)]
pub(crate) struct ContentHit {
    pub source:Source,
    pub line:usize,
    pub byte:usize,
    pub snippet:String,
    pub buffered:bool,
}
#[derive(Clone,Default)]
pub(crate) struct ContentResults {
    pub hits:Vec<ContentHit>,
    pub total:usize,
    pub checked:usize,
    pub skipped:usize,
    pub visited:usize,
    pub bytes:usize,
    pub limited:bool,
}
pub(crate) type BufferSnapshot=Vec<(Source,String)>;

#[derive(Clone)]
pub(crate) struct ExplorerPlan {
    pub query:String,
    pub filter:ExplorerFilter,
    pub revision:u64,
    nodes:Vec<ExplorerNode>,
    buffers:Arc<BufferSnapshot>,
    pub content:Option<Arc<ContentResults>>,
}
impl ExplorerPlan {
    pub fn build(query:&str,filter:ExplorerFilter,revision:u64)->io::Result<Self>{
        if query.len()>MAX_QUERY_BYTES || query.chars().any(char::is_control) {return Err(invalid("invalid explorer query"));}
        if filter==ExplorerFilter::Content {
            return Ok(Self{query:query.to_owned(),filter,revision,nodes:Vec::new(),buffers:Arc::new(Vec::new()),
                content:query.is_empty().then(||Arc::new(ContentResults::default()))});
        }
        let folded=query.to_ascii_lowercase();
        let terms=folded.split_whitespace().collect::<Vec<_>>();
        let mut nodes=Vec::new();
        // Precompute the bounded file names once, then match the path terms
        // against the numeric fixture namespace. No filesystem operation occurs here.
        let names=(0..FILES_PER_FOLDER).map(|n|format!("file-{n:03}.rs")).collect::<Vec<_>>();
        for folder in 0..FOLDER_COUNT {
            let name=format!("dir-{folder:03}");
            if filter!=ExplorerFilter::Files && terms.iter().all(|term|name.contains(*term)){
                nodes.push(ExplorerNode::Folder(folder));
            }
            if filter!=ExplorerFilter::Folders {
                for (file,filename) in names.iter().enumerate(){
                    let matched=terms.iter().all(|term|name.contains(*term)||filename.contains(*term)
                        || (term.contains('/') && format!("{name}/{filename}").contains(*term)));
                    if matched {nodes.push(ExplorerNode::File(folder,file));}
                }
            }
        }
        Ok(Self{query:query.to_owned(),filter,revision,nodes,buffers:Arc::new(Vec::new()),content:None})
    }
    pub fn with_buffers(mut self,buffers:BufferSnapshot)->Self {
        if self.filter==ExplorerFilter::Content{self.buffers=Arc::new(buffers);}
        self
    }
    pub fn resolve(&mut self,root:&Path,cancel:Option<&AtomicBool>)->io::Result<()>{
        if self.filter!=ExplorerFilter::Content || self.content.is_some(){return Ok(());}
        check_cancel(cancel)?;
        let mut result=ContentResults::default();
        'scan: for folder in 0..FOLDER_COUNT{
            for file in 0..FILES_PER_FOLDER{
                check_cancel(cancel)?;
                if result.bytes>=MAX_CONTENT_SCAN_BYTES{result.limited=true;break 'scan;}
                let source=Source::File{folder,file};
                result.visited+=1;
                let cached=self.buffers.iter().find(|(s,_)|*s==source);
                let buffered=cached.is_some();
                let remaining=MAX_CONTENT_SCAN_BYTES-result.bytes;
                let owned;
                let text=if let Some((_,text))=cached{
                    if text.len()>remaining{result.limited=true;break 'scan;}
                    result.bytes+=text.len();
                    text.as_str()
                }else{
                    let cap=(MAX_BUFFER_BYTES+1).min(remaining);
                    let opened=source_path(root,source).and_then(|path|regular_file(&path,MAX_BUFFER_BYTES as u64));
                    let Ok(file)=opened else{result.skipped+=1;continue;};
                    let mut data=Vec::new();
                    let read=file.take(cap as u64).read_to_end(&mut data);
                    result.bytes+=data.len();
                    if read.is_err(){result.skipped+=1;continue;}
                    // Reaching the cap cannot prove EOF. With a reduced cap,
                    // report partial coverage rather than classify truncated text.
                    if data.len()==cap && cap<=MAX_BUFFER_BYTES{
                        result.limited=true;break 'scan;
                    }
                    match classify(data){
                        Loaded::Text(text)=>{owned=text;owned.as_str()}
                        _=>{result.skipped+=1;continue;}
                    }
                };
                result.checked+=1;
                for (line,raw) in text.split_terminator('\n').enumerate(){
                    check_cancel(cancel)?;
                    let raw=raw.strip_suffix('\r').unwrap_or(raw);
                    for (byte,_) in raw.match_indices(self.query.as_str()){
                        check_cancel(cancel)?;
                        result.total+=1;
                        if result.hits.len()<MAX_CONTENT_RESULTS{
                            // Bounded snippet around the match, Unicode safe.
                            let start=raw.char_indices().map(|(i,_)|i).take_while(|&i|i<=byte.saturating_sub(48)).last().unwrap_or(0);
                            let snippet=raw[start..].chars().take(160).collect();
                            result.hits.push(ContentHit{source,line:line+1,byte,snippet,buffered});
                        }
                    }
                }
            }
        }
        check_cancel(cancel)?;
        self.buffers=Arc::new(Vec::new());
        self.content=Some(Arc::new(result));
        Ok(())
    }
    pub fn count(&self)->usize {
        if self.filter==ExplorerFilter::Content{self.content.as_ref().map_or(0,|r|r.hits.len())}
        else{self.nodes.len()}
    }
    pub fn hit(&self,index:usize)->Option<&ContentHit>{self.content.as_ref()?.hits.get(index)}
    pub fn last_start(&self)->usize {self.count().saturating_sub(1)/PAGE_SIZE*PAGE_SIZE}
    pub fn page(&self,root:&Path,start:usize,cancel:Option<&AtomicBool>)->io::Result<(Vec<Row>,bool)>{
        check_cancel(cancel)?;
        if self.filter==ExplorerFilter::Content{
            let result=self.content.as_ref().ok_or_else(||invalid("content scan not resolved"))?;
            if start%PAGE_SIZE!=0 || (start!=0 && start>=result.hits.len()){return Err(invalid("content page outside bounds"));}
            let end=(start+PAGE_SIZE).min(result.hits.len());
            let mut rows=Vec::with_capacity(end-start);
            for (index,hit) in result.hits[start..end].iter().enumerate(){
                check_cancel(cancel)?;
                let index=start+index;
                let text=format!("{}:{}:{}{} · {}",hit.source.name(),hit.line,hit.byte,
                    if hit.buffered{" [buffer]"}else{""},hit.snippet);
                rows.push(Row{index,text,action:Some(Action::ExplorerContentOpen{revision:self.revision,start,index}),
                    diff:None,diff_pair:None,terminal:None,chat:None,code:None,fold_action:None});
            }
            return Ok((rows,end<result.hits.len()));
        }
        if start%PAGE_SIZE!=0 || (self.nodes.is_empty() && start!=0)
            || (!self.nodes.is_empty() && start>=self.nodes.len()){return Err(invalid("explorer search page outside bounds"));}
        let end=(start+PAGE_SIZE).min(self.nodes.len());
        let mut rows=Vec::with_capacity(end-start);
        let mut checked_folder=None;
        for &node in &self.nodes[start..end] {
            check_cancel(cancel)?;
            let folder=match node {ExplorerNode::Folder(f)|ExplorerNode::File(f,_)=>f};
            if !checked_folder.as_ref().is_some_and(|(f,_)|*f==folder) {
                checked_folder=Some((folder,fixture_folder(root,folder)?));
            }
            let (_,path)=checked_folder.as_ref().ok_or_else(||invalid("missing folder"))?;
            let text=match node{
                ExplorerNode::Folder(f)=>format!("▸ dir-{f:03}"),
                ExplorerNode::File(f,n)=>{
                    let name=format!("file-{n:03}.rs");
                    let metadata=std::fs::symlink_metadata(path.join(&name))?;
                    if !metadata.file_type().is_file(){return Err(invalid("invalid explorer fixture entry"));}
                    format!("dir-{f:03}/{name} · {} B",metadata.len())
                }
            };
            rows.push(Row{index:node.id(),text,action:Some(Action::ExplorerOpen{revision:self.revision,start,node}),
                diff:None,diff_pair:None,terminal:None,chat:None,code:None,fold_action:None});
        }
        check_cancel(cancel)?;
        Ok((rows,end<self.nodes.len()))
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn search_matches_paths_terms_and_filters_without_disk()->io::Result<()>{
        let p=ExplorerPlan::build("DIR-002 file-003",ExplorerFilter::All,7)?;
        assert_eq!(p.nodes,vec![ExplorerNode::File(2,3)]);
        assert_eq!(ExplorerPlan::build("dir-002/file-003.rs",ExplorerFilter::Files,8)?.nodes,p.nodes);
        assert_eq!(ExplorerPlan::build("dir-002",ExplorerFilter::Folders,9)?.count(),1);
        assert_eq!(ExplorerPlan::build("",ExplorerFilter::Files,10)?.count(),FOLDER_COUNT*FILES_PER_FOLDER);
        assert_eq!(ExplorerPlan::build("",ExplorerFilter::All,11)?.count(),FOLDER_COUNT*(FILES_PER_FOLDER+1));
        assert!(ExplorerPlan::build("../not-a-fixture",ExplorerFilter::All,12)?.nodes.is_empty());
        assert!(ExplorerPlan::build("\n",ExplorerFilter::All,13).is_err());
        assert!(ExplorerPlan::build(&"x".repeat(MAX_QUERY_BYTES+1),ExplorerFilter::All,14).is_err());
        Ok(())
    }
    #[test]
    fn content_scan_counts_all_matches_and_retains_only_bounded_hits()->io::Result<()>{
        let temp=tempfile::tempdir()?;
        let root=temp.path();
        std::fs::create_dir_all(root.join("tree/dir-000"))?;
        std::fs::write(root.join("tree/dir-000/file-000.rs"),"disk needle")?;
        std::fs::write(root.join("tree/dir-000/file-001.rs"),"needle\n".repeat(MAX_CONTENT_RESULTS+3))?;
        let source=Source::File{folder:0,file:0};
        let mut p=ExplorerPlan::build("needle",ExplorerFilter::Content,7)?
            .with_buffers(vec![(source,"é needle\r\nneedle".into())]);
        assert!(p.page(root,0,None).is_err());
        p.resolve(root,None)?;
        let r=p.content.as_ref().ok_or_else(||invalid("content"))?;
        assert_eq!(r.total,MAX_CONTENT_RESULTS+5);
        assert_eq!(r.hits.len(),MAX_CONTENT_RESULTS);
        assert_eq!(r.checked,2);
        assert_eq!(r.skipped,FOLDER_COUNT*FILES_PER_FOLDER-2);
        assert!(r.hits[0].buffered);
        assert_eq!((r.hits[0].line,r.hits[0].byte),(1,3));
        assert_eq!(p.page(root,0,None)?.0[0].action,Some(Action::ExplorerContentOpen{revision:7,start:0,index:0}));
        assert_eq!(p.page(root,p.last_start(),None)?.0.len(),MAX_CONTENT_RESULTS%PAGE_SIZE);
        Ok(())
    }
    #[test]
    fn cancelled_content_scan_does_not_publish_snapshot()->io::Result<()>{
        let temp=tempfile::tempdir()?;
        let mut p=ExplorerPlan::build("needle",ExplorerFilter::Content,1)?;
        let cancel=AtomicBool::new(true);
        assert_eq!(p.resolve(temp.path(),Some(&cancel)).err().map(|e|e.kind()),Some(io::ErrorKind::Interrupted));
        assert!(p.content.is_none());
        Ok(())
    }
    #[test]
    fn validates_only_visible_matches_and_cancellation()->io::Result<()>{
        let temp=tempfile::tempdir()?;
        let root=temp.path();
        std::fs::create_dir_all(root.join("tree/dir-000"))?;
        for file in 0..FILES_PER_FOLDER {std::fs::write(root.join(format!("tree/dir-000/file-{file:03}.rs")),"x")?;}
        let p=ExplorerPlan::build("",ExplorerFilter::Files,3)?;
        let (rows,more)=p.page(root,0,None)?;
        assert_eq!(rows.len(),PAGE_SIZE);
        assert!(more);
        assert_eq!(rows[0].action,Some(Action::ExplorerOpen{revision:3,start:0,node:ExplorerNode::File(0,0)}));
        assert!(p.page(root,PAGE_SIZE,None).is_err());
        let cancel=AtomicBool::new(true);
        assert_eq!(p.page(root,0,Some(&cancel)).err().map(|e|e.kind()),Some(io::ErrorKind::Interrupted));
        let empty=ExplorerPlan::build("no matches",ExplorerFilter::Files,4)?;
        assert_eq!(empty.page(root,0,None)?,(Vec::new(),false));
        assert!(empty.page(root,PAGE_SIZE,None).is_err());
        Ok(())
    }
}
