//! Search the deterministic fixture namespace, never enumerate an arbitrary disk tree.
//! Only the requested page is checked on disk. A logical match is not proof of existence.
use std::{io, path::Path, sync::atomic::AtomicBool};
use crate::{Action, Row, PAGE_SIZE, FOLDER_COUNT, FILES_PER_FOLDER, MAX_QUERY_BYTES,
    fixture_folder, invalid, chat_index::check_cancel};

#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash,Default)]
pub enum ExplorerFilter { #[default] All, Folders, Files }
#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash)]
pub struct ExplorerToken { pub revision:u64 }
#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash)]
pub enum ExplorerNode { Folder(usize), File(usize,usize) }
impl ExplorerNode {
    fn id(self)->usize {
        match self { Self::Folder(f)=>f*(FILES_PER_FOLDER+1), Self::File(f,n)=>f*(FILES_PER_FOLDER+1)+n+1 }
    }
}
pub(crate) struct ExplorerPlan {
    pub query:String,
    pub filter:ExplorerFilter,
    pub revision:u64,
    nodes:Vec<ExplorerNode>,
}
impl ExplorerPlan {
    pub fn build(query:&str,filter:ExplorerFilter,revision:u64)->io::Result<Self>{
        if query.len()>MAX_QUERY_BYTES || query.chars().any(char::is_control) {return Err(invalid("invalid explorer query"));}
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
        Ok(Self{query:query.to_owned(),filter,revision,nodes})
    }
    pub fn count(&self)->usize {self.nodes.len()}
    pub fn last_start(&self)->usize {self.count().saturating_sub(1)/PAGE_SIZE*PAGE_SIZE}
    pub fn page(&self,root:&Path,start:usize,cancel:Option<&AtomicBool>)->io::Result<(Vec<Row>,bool)>{
        check_cancel(cancel)?;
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
