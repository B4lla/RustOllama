//! Exclusive, newly created cgroup-v2 lifecycle primitive. This is not a
//! sandbox, permission broker, or atomic spawn capability. The caller must
//! own a trusted exclusively delegated parent (no external migration or
//! provider write access). No adoption of an existing group or bare-PID kill.
use super::{ProcessRef,Review,os_identity::{self,ProcessState}};
use rustix::fs::{self,AtFlags,Mode,OFlags};
use std::{fs::File,io::{Read,Write},os::{fd::{AsFd,BorrowedFd},unix::fs::MetadataExt},path::{Component,Path}};

const MAX_EVENTS:u64=4096;
const MAX_MEMBERS:u64=64*1024;
const CGROUP2_MAGIC:i64=0x63677270;
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum Error{Path,Io,Identity,Busy,Correlation,Unknown,Limit}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub struct Identity{pub device:u64,pub inode:u64}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum Population{Empty,Populated}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum Stop{NotRequested,Acknowledged,Uncertain}
fn fs_check(file:&File)->Result<(),Error>{
    if fs::fstatfs(file).map_err(|_|Error::Io)?.f_type as i64!=CGROUP2_MAGIC{return Err(Error::Path);}
    Ok(())
}
fn identity(file:&File)->Result<Identity,Error>{
    fs_check(file)?;
    let m=file.metadata().map_err(|_|Error::Io)?;
    if !m.is_dir(){return Err(Error::Path);}
    Ok(Identity{device:m.dev(),inode:m.ino()})
}
fn flags()->OFlags{OFlags::RDONLY|OFlags::DIRECTORY|OFlags::NOFOLLOW|OFlags::CLOEXEC}
fn child_dir(parent:&File,name:&str)->Result<File,Error>{
    let file=File::from(fs::openat(parent,name,flags(),Mode::empty()).map_err(|_|Error::Io)?);
    fs_check(&file)?;Ok(file)
}
fn parent_dir(path:&Path)->Result<File,Error>{
    let root=Path::new("/sys/fs/cgroup");
    let relative=path.strip_prefix(root).map_err(|_|Error::Path)?;
    if relative.as_os_str().is_empty()||path.as_os_str().len()>4096{return Err(Error::Path);}
    let mut dir=File::from(fs::open(root,flags(),Mode::empty()).map_err(|_|Error::Io)?);
    let device=identity(&dir)?.device;
    for part in relative.components(){
        let Component::Normal(name)=part else{return Err(Error::Path);};
        dir=child_dir(&dir,name.to_str().ok_or(Error::Path)?)?;
        if identity(&dir)?.device!=device{return Err(Error::Path);}
    }
    if std::fs::canonicalize(path).map_err(|_|Error::Path)?!=path{return Err(Error::Path);}
    Ok(dir)
}
fn open_control(group:&File,name:&str,access:OFlags)->Result<File,Error>{
    let file=File::from(fs::openat(group,name,access|OFlags::NOFOLLOW|OFlags::CLOEXEC,
        Mode::empty()).map_err(|_|Error::Io)?);
    fs_check(&file)?;
    let m=file.metadata().map_err(|_|Error::Io)?;
    if !m.is_file()||m.dev()!=identity(group)?.device{return Err(Error::Path);}
    Ok(file)
}
fn read_control(group:&File,name:&str,limit:u64)->Result<String,Error>{
    let mut text=String::new();
    open_control(group,name,OFlags::RDONLY)?.take(limit+1).read_to_string(&mut text).map_err(|_|Error::Io)?;
    if text.len() as u64>limit{return Err(Error::Limit);}
    Ok(text)
}
fn population(group:&File)->Result<Population,Error>{
    let text=read_control(group,"cgroup.events",MAX_EVENTS)?;
    let mut result=None;
    for line in text.lines(){
        let mut words=line.split_ascii_whitespace();
        let name=words.next().ok_or(Error::Unknown)?;
        let value=words.next().ok_or(Error::Unknown)?;
        if words.next().is_some()||value.parse::<u64>().is_err(){return Err(Error::Unknown);}
        if name=="populated"{
            if result.is_some(){return Err(Error::Unknown);}
            result=Some(match value{"0"=>Population::Empty,"1"=>Population::Populated,_=>return Err(Error::Unknown)});
        }
    }
    result.ok_or(Error::Unknown)
}
fn direct_member(group:&File,pid:u32)->Result<bool,Error>{
    let raw=read_control(group,"cgroup.procs",MAX_MEMBERS)?;
    let mut seen=false;
    for line in raw.lines(){
        let value=line.parse::<u32>().map_err(|_|Error::Unknown)?;
        if value==0{return Err(Error::Unknown);}
        if value==pid{seen=true;}
    }
    Ok(seen)
}
/// Custody of exactly one freshly allocated directory. The private parent
/// and retained group handle must stay with this owner until cleanup. Dropping
/// is intentionally not an automatic kill or evidence of release.
pub struct Custody{
    parent:File,group:File,name:String,id:Identity,review:Review,
    process:Option<ProcessRef>,stop:Stop,removed:bool,
}
impl Custody{
    /// Called only after the supervisor has reserved the exact review and
    /// trusted host has established exclusive delegation. Generate a fresh
    /// child; mkdirat must succeed, never reuse or adopt an old name.
    pub fn create(delegated_parent:&Path,review:&Review)->Result<Self,Error>{
        let parent=parent_dir(delegated_parent)?;
        let mut nonce=[0u8;16];getrandom::fill(&mut nonce).map_err(|_|Error::Io)?;
        let suffix=nonce.iter().map(|b|format!("{b:02x}")).collect::<Vec<_>>().join("");
        let name=format!("rust-ai-claude-{suffix}");
        fs::mkdirat(&parent,name.as_str(),Mode::RUSR|Mode::WUSR|Mode::XUSR).map_err(|_|Error::Io)?;
        // A failure after mkdir leaves the new group for trusted offline
        // inspection; no automatic deletion based on a stale name.
        let group=child_dir(&parent,&name)?;
        let id=identity(&group)?;
        if id.device!=identity(&parent)?.device||population(&group)?!=Population::Empty{
            return Err(Error::Unknown);
        }
        // Require domain group and working control-file access before spawn.
        if read_control(&group,"cgroup.type",MAX_EVENTS)?.trim()!="domain"{return Err(Error::Path);}
        let _kill=open_control(&group,"cgroup.kill",OFlags::WRONLY)?;
        Ok(Self{parent,group,name,id,review:review.clone(),process:None,stop:Stop::NotRequested,removed:false})
    }
    fn check(&self,review:&Review)->Result<(),Error>{
        if self.removed||&self.review!=review{return Err(Error::Correlation);}
        if identity(&self.group)?!=self.id||identity(&child_dir(&self.parent,&self.name)?)?!=self.id{
            return Err(Error::Identity);
        }
        Ok(())
    }
    pub fn identity(&self)->Identity{self.id}
    /// Borrowed directory descriptor for the trusted atomic native launcher.
    /// No API for migrating a running arbitrary PID into this group.
    pub fn launch_directory(&self,review:&Review)->Result<BorrowedFd<'_>,Error>{
        self.check(review)?;
        if self.process.is_some()||self.stop!=Stop::NotRequested||population(&self.group)?!=Population::Empty{
            return Err(Error::Busy);
        }
        Ok(self.group.as_fd())
    }
    /// Correlate a process already created inside the owned group. Membership
    /// and exact executable/start identity must agree before and after the
    /// sample. This does not itself prove atomic/suspended creation.
    pub fn bind_spawn(&mut self,review:&Review,process:&ProcessRef)->Result<(),Error>{
        self.check(review)?;
        if self.process.is_some()||self.stop!=Stop::NotRequested||process.pid==0||process.pid==std::process::id(){
            return Err(Error::Busy);
        }
        if !direct_member(&self.group,process.pid)?{return Err(Error::Identity);}
        let observed=os_identity::sample_executable(process.pid,review.verified.target.executable()).map_err(|_|Error::Identity)?;
        if &observed.process!=process||observed.state==ProcessState::ZombieOrDead||
            !direct_member(&self.group,process.pid)?{return Err(Error::Identity);}
        self.check(review)?;
        self.process=Some(process.clone());Ok(())
    }
    pub fn population(&self,review:&Review)->Result<Population,Error>{
        self.check(review)?;population(&self.group)
    }
    pub fn stop_state(&self)->Stop{self.stop}
    /// Terminate descendants of the newly created and retained group only.
    /// Requires a correlated spawn. A failed/partial write is uncertain,
    /// never retried automatically. Kernel ACK is not release.
    pub fn request_stop(&mut self,review:&Review)->Result<(),Error>{
        self.check(review)?;
        if self.process.is_none(){return Err(Error::Correlation);}
        match self.stop{
            Stop::Acknowledged=>return Ok(()),
            Stop::Uncertain=>return Err(Error::Unknown),
            Stop::NotRequested=>{},
        }
        self.stop=Stop::Uncertain;
        let mut kill=open_control(&self.group,"cgroup.kill",OFlags::WRONLY)?;
        if kill.write(b"1").map_err(|_|Error::Unknown)?!=1{return Err(Error::Unknown);}
        self.stop=Stop::Acknowledged;
        Ok(())
    }
    /// Remove only the exact empty directory, no recursive cleanup. Empty
    /// population is not proof of terminal absence or escaped descendants.
    /// Keep ownership if a child group exists or removal fails.
    pub fn remove_empty(&mut self,review:&Review)->Result<(),Error>{
        self.check(review)?;
        if population(&self.group)?!=Population::Empty{return Err(Error::Busy);}
        if self.process.as_ref().is_some_and(|p|!matches!(os_identity::compare(p),
            Ok(os_identity::Comparison::Different|os_identity::Comparison::NotObserved)|
            Ok(os_identity::Comparison::Same(os_identity::Sample{state:ProcessState::ZombieOrDead,..})))){
            return Err(Error::Unknown);
        }
        self.check(review)?;
        fs::unlinkat(&self.parent,self.name.as_str(),AtFlags::REMOVEDIR).map_err(|_|Error::Unknown)?;
        self.removed=true;Ok(())
    }
}
