//! Product composition of the existing ai-workspace folder registry.
//! The caller retains the F01 product lease. No editor or process is opened.
use ai_workspace::{FolderBinding,FolderBindings,FolderOrigin,BindingReview};
use ai_provider_gateway::claude::manual::native::catalog::windows::foreground;
use ai_domain::{ProjectId,WorkspaceId};
use std::path::{Path,PathBuf};
use crate::windows_product_credentials::Error;

fn w<T>(r:ai_workspace::Result<T>)->Result<T,Error>{r.map_err(Error::Workspace)}
fn local(path:&Path)->Result<PathBuf,Error>{
    crate::claude_windows_desktop::local_path(path).map_err(|_|Error::Denied)
}
pub(crate) struct Registry{
    root:PathBuf,
    inner:FolderBindings,
}
impl Registry{
    pub(crate) fn initialize(root:&Path)->Result<(),Error>{
        let dir=foreground::initialize_workspace_registry(root)?;
        let store=w(FolderBindings::open(&dir))?;
        w(store.require_quiescent())?;
        foreground::workspace_registry(root)?;
        Ok(())
    }
    pub(crate) fn open(root:&Path)->Result<Self,Error>{
        let dir=foreground::workspace_registry(root)?;
        let inner=w(FolderBindings::open_existing(&dir))?;
        foreground::workspace_registry(root)?;
        w(inner.require_quiescent())?;
        Ok(Self{root:root.to_owned(),inner})
    }
    pub(crate) fn review(&self,workspace:&WorkspaceId,project:&ProjectId,folder:&Path,control:&Path,origin:FolderOrigin,admin:Option<&Path>)->Result<BindingReview,Error>{
        let folder=local(folder)?;
        let control=local(control)?;
        let admin=admin.map(local).transpose()?;
        foreground::verify_workspace_native_overlap(&self.root,&folder,&control,admin.as_deref())?;
        w(self.inner.require_quiescent())?;
        let review=match (origin,admin.as_deref()){
            (FolderOrigin::ExistingGitWorktree,Some(admin))=>w(self.inner.review_worktree(workspace.as_str(),project.as_str(),&folder,&control,admin))?,
            (FolderOrigin::Folder|FolderOrigin::ExistingGit,None)=>w(self.inner.review(workspace.as_str(),project.as_str(),&folder,&control,origin))?,
            _=>return Err(Error::Denied),
        };
        foreground::workspace_registry(&self.root)?;
        Ok(review)
    }
    pub(crate) fn register(&mut self,workspace:&WorkspaceId,project:&ProjectId,review:&BindingReview)->Result<FolderBinding,Error>{
        let b=&review.binding;
        let fresh=self.review(workspace,project,&b.root,&b.control,b.origin,b.worktree_admin.as_deref())?;
        if fresh!=*review{return Err(Error::Denied);}
        let bound=w(self.inner.register(review,true)).map_err(|_|Error::ReconciliationRequired)?;
        self.recheck(workspace,project,&bound).map_err(|_|Error::ReconciliationRequired)?;
        Ok(bound)
    }
    pub(crate) fn resolve(&self,workspace:&WorkspaceId,project:&ProjectId)->Result<FolderBinding,Error>{
        let b=w(self.inner.revalidate_registered(workspace.as_str(),project.as_str()))?;
        foreground::verify_workspace_native_overlap(&self.root,&b.root,&b.control,b.worktree_admin.as_deref())?;
        self.recheck(workspace,project,&b)?;
        Ok(b)
    }
    // Called while the native catalogue lease is held: never acquire that
    // lease again. NativeAccountReview separately pins the exact workspace.
    pub(crate) fn recheck(&self,workspace:&WorkspaceId,project:&ProjectId,expected:&FolderBinding)->Result<(),Error>{
        foreground::workspace_registry(&self.root)?;
        let fresh=w(self.inner.revalidate_registered(workspace.as_str(),project.as_str()))?;
        if fresh!=*expected{return Err(Error::Denied);}
        foreground::verify_workspace_directories(&self.root,&fresh.root,&fresh.control,fresh.worktree_admin.as_deref())?;
        Ok(())
    }
}
