//! Local F09 import for the exact workspace of the retained native run.
//! No IPC path opening, traversal, symlink following or implicit export.
//! The principal supplies live classification/ACL; human selection alone
//! is not a classification or network export authority.
use super::codex_physical::PhysicalBoundary;
use crate::provider_auth_launcher::Terminal;
use ai_context_engine::{Scope, attachment_context::{self,Prepared},
    attachment_lifecycle::{Registry,Lease}, retrieval::{Admission,Label,SourceRef,content_hash},
    text_attachments::{self as text,TextAttachment,Grant,Limits}};
use ai_provider_gateway::lifecycle::process::managed::TextRoute;
use ai_domain::EvidenceId;
use rustix::fs::{self as rx,Mode,OFlags,ResolveFlags};
use std::{fs::{File,Metadata},io::{self,Read},os::unix::fs::MetadataExt,
    path::{Path,PathBuf},time::Duration};

const MAX_BYTES:usize=256*1024;
fn denied()->io::Error{io::Error::other("Local attachment refused")}
fn scope_for(route:&TextRoute)->Scope{
    let s=&route.binding().selection().scope;
    Scope{owner:s.owner.clone(),workspace:s.workspace.clone(),project:s.project.clone(),
        conversation:s.conversation.clone()}
}
fn same(a:&Metadata,b:&Metadata)->bool{
    a.is_file()&&b.is_file()&&a.dev()==b.dev()&&a.ino()==b.ino()&&a.uid()==b.uid()
        &&a.mode()==b.mode()&&a.nlink()==b.nlink()&&a.len()==b.len()
        &&a.mtime()==b.mtime()&&a.mtime_nsec()==b.mtime_nsec()
        &&a.ctime()==b.ctime()&&a.ctime_nsec()==b.ctime_nsec()
}
fn label(path:&str)->io::Result<Label>{
    let label=Label::parse(path).map_err(|_|denied())?;
    // Deliberately refuse hidden/configuration paths as a local baseline;
    // a separate classifier still has to approve ordinary-looking files.
    if path.split('/').any(|p|p.starts_with('.')||matches!(p.to_ascii_lowercase().as_str(),
        "id_rsa"|"id_ed25519"|"credentials"|"secrets"|"auth.json"|"config.toml"))
        {return Err(denied());}
    Ok(label)
}
fn open(root:&File,label:&Label,uid:u32,read:bool)->io::Result<File>{
    let flags=if read{OFlags::RDONLY|OFlags::NONBLOCK}else{OFlags::PATH};
    // Linux openat2 fails closed on unsupported kernels. NO_XDEV includes
    // bind mounts, and NO_SYMLINKS prevents intermediate symlink traversal.
    let f=File::from(rx::openat2(root,label.as_str(),flags|OFlags::CLOEXEC|OFlags::NOFOLLOW,
        Mode::empty(),ResolveFlags::BENEATH|ResolveFlags::NO_SYMLINKS|ResolveFlags::NO_XDEV)?);
    let m=f.metadata()?;
    if !m.is_file()||m.uid()!=uid||m.nlink()!=1||m.mode()&0o7022!=0
        ||m.len()==0||m.len()>MAX_BYTES as u64{return Err(denied());}
    Ok(f)
}
fn snapshot(root:&File,label:&Label,uid:u32,expected:&Metadata)->io::Result<Vec<u8>>{
    let f=open(root,label,uid,true)?;
    if !same(expected,&f.metadata()?){return Err(denied());}
    let mut bytes=Vec::new();
    (&f).take((MAX_BYTES+1) as u64).read_to_end(&mut bytes)?;
    if bytes.len()>MAX_BYTES||bytes.len() as u64!=expected.len()
        ||!same(expected,&f.metadata()?)||!same(expected,&open(root,label,uid,false)?.metadata()?){
        return Err(denied());
    }
    Ok(bytes)
}
/// Locally imported, immutable decoded text. No Debug, no serialization,
/// no export authority. Keep this object alive while borrowing a Prepared.
pub struct ImportedText{
    root:File,root_path:PathBuf,uid:u32,metadata:Metadata,
    scope:Scope,revision:u64,original:SourceRef,text:TextAttachment,
    route:TextRoute,evidence:EvidenceId,
}
impl ImportedText{
    /// Selection by the trusted local owner; no raw path from a model.
    /// The classifier must independently inspect the current authoritative
    /// ACL/classification; Unknown/Sensitive/Ignored are never accepted.
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn import(
        boundary:&PhysicalBoundary,route:TextRoute,relative:&str,revision:u64,
        evidence:EvidenceId,terminal:&mut Terminal,
        mut classify:impl FnMut(&Scope,&Path,&Metadata)->Admission,
    )->io::Result<Self>{
        if revision==0{return Err(denied());}
        let (root,root_path,uid)=boundary.attachment_root()?;
        let label=label(relative)?;
        let metadata=open(&root,&label,uid,false)?.metadata()?;
        let scope=scope_for(&route);
        let path=root_path.join(label.as_str());
        if classify(&scope,&path,&metadata)!=Admission::ApprovedLocalText{return Err(denied());}
        let description=format!("Import local text only, not export. Workspace file {} ({} bytes), conversation {}.",
            path.to_string_lossy().escape_default(),metadata.len(),scope.conversation.as_str().escape_default());
        if !terminal.challenge(&description,Duration::from_secs(30)).await.unwrap_or(false){
            return Err(denied());
        }
        boundary.check()?;
        if classify(&scope,&path,&metadata)!=Admission::ApprovedLocalText{return Err(denied());}
        let bytes=snapshot(&root,&label,uid,&metadata)?;
        let original=SourceRef{label,hash:content_hash(&bytes)};
        let grant=Grant{scope:&scope,revision,original:&original,admission:Admission::ApprovedLocalText};
        let text=text::ingest(&scope,revision,&original,&grant,bytes.as_slice(),
            Limits{input_bytes:MAX_BYTES,output_bytes:MAX_BYTES},||false).map_err(|_|denied())?;
        boundary.check()?;
        if classify(&scope,&path,&metadata)!=Admission::ApprovedLocalText{return Err(denied());}
        Ok(Self{root,root_path,uid,metadata,scope,revision,original,text,route,evidence})
    }
    pub fn source(&self)->&SourceRef{&self.original}
    pub fn scope(&self)->&Scope{&self.scope}
    /// Full file hash and pinned path are checked again at use. No cached
    /// read grant survives a changed file, workspace, route or classification.
    pub fn recheck(&self,boundary:&PhysicalBoundary,route:&TextRoute,
        mut classify:impl FnMut(&Scope,&Path,&Metadata)->Admission)->io::Result<()>{
        if route!=&self.route||scope_for(route)!=self.scope{return Err(denied());}
        let (root,path,uid)=boundary.attachment_root()?;
        let a=root.metadata()?;let b=self.root.metadata()?;
        if path!=self.root_path||uid!=self.uid||a.dev()!=b.dev()||a.ino()!=b.ino(){
            return Err(denied());
        }
        self.recheck_source(route,&mut classify)?;
        boundary.check()?;
        Ok(())
    }
    fn recheck_source(&self,route:&TextRoute,mut classify:impl FnMut(&Scope,&Path,&Metadata)->Admission)->io::Result<()>{
        if route!=&self.route||scope_for(route)!=self.scope
            ||std::fs::canonicalize(&self.root_path)?!=self.root_path{return Err(denied());}
        let pinned=self.root.metadata()?;
        let named=std::fs::symlink_metadata(&self.root_path)?;
        if !named.is_dir()||pinned.dev()!=named.dev()||pinned.ino()!=named.ino(){return Err(denied());}
        let path=self.root_path.join(self.original.label.as_str());
        if classify(&self.scope,&path,&self.metadata)!=Admission::ApprovedLocalText{return Err(denied());}
        let bytes=snapshot(&self.root,&self.original.label,self.uid,&self.metadata)?;
        if content_hash(&bytes)!=self.original.hash{return Err(denied());}
        if classify(&self.scope,&path,&self.metadata)!=Admission::ApprovedLocalText{return Err(denied());}
        Ok(())
    }
    /// For use inside the guarded runtime's read/export callback. Require
    /// the exact whole decoded fragment, not merely a matching label/hash.
    pub fn check_fragment(&self,route:&TextRoute,fragment:&Prepared<'_>,
        classify:impl FnMut(&Scope,&Path,&Metadata)->Admission)->io::Result<()>{
        self.recheck_source(route,classify)?;
        let grant=Grant{scope:&self.scope,revision:self.revision,original:&self.original,
            admission:Admission::ApprovedLocalText};
        let text=self.text.verified_text(&grant,MAX_BYTES).map_err(|_|denied())?;
        let expected=attachment_context::decoded_text(&self.text,&grant,0..text.len(),MAX_BYTES,self.evidence.clone())
            .map_err(|_|denied())?;
        if fragment.scope()!=expected.scope()||fragment.revision()!=expected.revision()
            ||fragment.original()!=expected.original()||fragment.derivative()!=expected.derivative()
            ||fragment.provenance()!=expected.provenance()||fragment.origin()!=expected.origin()
            ||fragment.text()!=expected.text(){return Err(denied());}
        Ok(())
    }
    /// Rehydrate the local lifecycle only after a fresh physical check.
    /// This still does not grant network export; F09 review is separate.
    pub fn prepare<'a>(&'a self,boundary:&PhysicalBoundary,route:&TextRoute,
        registry:&mut Registry,classify:impl FnMut(&Scope,&Path,&Metadata)->Admission)
        ->io::Result<(Prepared<'a>,Lease)>{
        self.recheck(boundary,route,classify)?;
        let grant=Grant{scope:&self.scope,revision:self.revision,original:&self.original,
            admission:Admission::ApprovedLocalText};
        let len=self.text.verified_text(&grant,MAX_BYTES).map_err(|_|denied())?.len();
        let fragment=attachment_context::decoded_text(&self.text,&grant,0..len,MAX_BYTES,self.evidence.clone())
            .map_err(|_|denied())?;
        registry.register(&self.scope,registry.epoch(),self.original.clone(),true).map_err(|_|denied())?;
        let lease=registry.lease(&self.scope,&self.original).map_err(|_|denied())?;
        Ok((fragment,lease))
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn rejects_traversal_hidden_and_sensitive_names(){
        for p in ["../outside.txt","/absolute.txt","a/../b.txt",".git/config","a/.env","auth.json","secrets"]{
            assert!(label(p).is_err());
        }
        assert!(label("src/main.rs").is_ok());
    }
}
