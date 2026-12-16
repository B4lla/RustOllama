//! Windows external-session fence with stable, preprovisioned file name.
//! No directory-entry mutations during a normal user session. Provisioning
//! requires the offline volume barrier before Idle may be published.
//! A torn, missing or unexpected record never authorizes the fixed route.
use super::{Error,journal,read_bounded,verify_open};
use sha2::{Digest,Sha256};
use std::{fs::File,io::{Read,Seek,SeekFrom,Write},path::{Path,PathBuf}};

pub(super) const NAME:&str="claude-external-state-v2";
const MAGIC:&[u8;8]=b"RCLFv2\0\0";
const RESTART_MAGIC:&[u8;8]=b"RCLFv3\0\0";
const SIZE:usize=8+1+32+32;
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(super) enum Phase{Idle,Pending,Provisioning}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
struct State{phase:Phase,nonce:[u8;32],restart:bool}
impl State{
    fn fresh(phase:Phase)->Result<Self,Error>{
        let mut nonce=[0u8;32];getrandom::fill(&mut nonce).map_err(|_|Error::Io)?;
        if nonce==[0;32]{return Err(Error::Uncertain);}
        Ok(Self{phase,nonce,restart:false})
    }
    fn encode(self)->[u8;SIZE]{
        let mut raw=[0u8;SIZE];raw[..8].copy_from_slice(if self.restart{RESTART_MAGIC}else{MAGIC});
        raw[8]=match self.phase{Phase::Idle=>0,Phase::Pending=>1,Phase::Provisioning=>2};
        raw[9..41].copy_from_slice(&self.nonce);
        let digest=Sha256::digest(&raw[..41]);raw[41..].copy_from_slice(&digest);raw
    }
    fn decode(raw:&[u8])->Result<Self,Error>{
        if raw.len()!=SIZE{return Err(Error::Uncertain);}
        let restart=if &raw[..8]==MAGIC{false}else if &raw[..8]==RESTART_MAGIC{true}else{return Err(Error::Uncertain);};
        let phase=match raw[8]{0=>Phase::Idle,1=>Phase::Pending,2=>Phase::Provisioning,_=>return Err(Error::Uncertain)};
        let nonce:[u8;32]=raw[9..41].try_into().map_err(|_|Error::Uncertain)?;
        if nonce==[0;32]||Sha256::digest(&raw[..41])[..]!=raw[41..]{return Err(Error::Uncertain);}
        if restart&&(phase!=Phase::Pending||nonce[16..]==[0;16]){return Err(Error::Uncertain);}
        Ok(Self{phase,nonce,restart})
    }
    #[cfg(feature="claude-windows-maintenance-lab")]
    fn recoverable(binding:[u8;8],uptime:u64)->Result<Self,Error>{
        let mut state=Self::fresh(Phase::Pending)?;
        state.nonce.copy_within(0..16,16);
        state.nonce[..8].copy_from_slice(&uptime.to_le_bytes());
        state.nonce[8..16].copy_from_slice(&binding);
        state.restart=true;
        if uptime==0||state.nonce[16..]==[0;16]{return Err(Error::Uncertain);}
        Ok(state)
    }
    #[cfg(feature="claude-windows-maintenance-lab")]
    fn prior_boot(&self,binding:[u8;8],uptime:u64)->bool{
        if !self.restart||self.phase!=Phase::Pending||self.nonce[8..16]!=binding{return false;}
        let Ok(raw)=self.nonce[..8].try_into() else{return false;};
        let previous=u64::from_le_bytes(raw);
        uptime.checked_add(2000).is_some_and(|now|now<previous)
    }
}
fn read(root:&Path)->Result<Option<State>,Error>{
    read_bounded(root,&root.join(NAME))?.map(|raw|State::decode(&raw)).transpose()
}
pub(super) fn idle_stamp(root:&Path)->Result<Option<[u8;32]>,Error>{
    match read(root)?{
        None=>Ok(None),
        Some(State{phase:Phase::Idle,nonce,..})=>Ok(Some(nonce)),
        Some(State{phase:Phase::Pending,..})=>Err(Error::Busy),
        Some(State{phase:Phase::Provisioning,..})=>Err(Error::Uncertain),
    }
}
pub(super) fn provisioned_idle(root:&Path)->Result<bool,Error>{
    Ok(idle_stamp(root)?.is_some())
}
pub(super) fn check_idle(root:&Path)->Result<(),Error>{
    match read(root)?{
        None|Some(State{phase:Phase::Idle,..})=>Ok(()),
        Some(State{phase:Phase::Pending,..})=>Err(Error::Busy),
        Some(State{phase:Phase::Provisioning,..})=>Err(Error::Uncertain),
    }
}
pub(super) fn pending_bytes(root:&Path)->Result<Option<Vec<u8>>,Error>{
    match read(root)?{
        None|Some(State{phase:Phase::Idle,..})=>Ok(None),
        Some(state@State{phase:Phase::Pending,..})=>Ok(Some(state.encode().to_vec())),
        Some(State{phase:Phase::Provisioning,..})=>Err(Error::Uncertain),
    }
}
/// Hold the no-delete file handle while a normal-user external operation
/// is in flight. All transitions verify the exact prior bytes, write the
/// same fixed length and call FlushFileBuffers through File::sync_all.
pub(super) struct Guard{root:PathBuf,file:File,state:State}
impl Guard{
    #[cfg(test)]
    pub(super) fn provision(root:&Path,flush:impl FnOnce()->Result<(),Error>)->Result<Self,Error>{
        let file=journal::private_options().read(true).write(true).create_new(true)
            .open(root.join(NAME)).map_err(|_|Error::Io)?;
        Self::provision_with(root,file,flush)
    }
    #[cfg(any(test,feature="claude-windows-maintenance-lab"))]
    pub(super) fn provision_with(root:&Path,mut file:File,flush:impl FnOnce()->Result<(),Error>)->Result<Self,Error>{
        let path=root.join(NAME);
        let state=State::fresh(Phase::Provisioning)?;
        verify_open(root,&path,&file)?;
        if file.metadata().map_err(|_|Error::Io)?.len()!=0{return Err(Error::Uncertain);}
        file.write_all(&state.encode()).and_then(|()|file.sync_all()).map_err(|_|Error::Uncertain)?;
        let mut guard=Self{root:root.to_owned(),file,state};
        guard.check()?;
        // Directory-entry barrier must succeed before the first Idle write.
        // On interruption the provisioning state remains non-admissible.
        flush()?;
        guard.transition(Phase::Provisioning,Phase::Idle)?;
        Ok(guard)
    }
    /// A valid Provisioning record cannot have admitted a fixed launch.
    /// Do not treat Pending, torn bytes or missing files as Provisioning.
    #[cfg(feature="claude-windows-maintenance-lab")]
    pub(super) fn open_provisioning(root:&Path)->Result<Self,Error>{
        let state=read(root)?.ok_or(Error::Missing)?;
        if state.phase!=Phase::Provisioning{return Err(Error::Uncertain);}
        let file=journal::private_options().read(true).write(true)
            .open(root.join(NAME)).map_err(|_|Error::Io)?;
        let mut guard=Self{root:root.to_owned(),file,state};
        guard.check()?;Ok(guard)
    }
    #[cfg(feature="claude-windows-maintenance-lab")]
    pub(super) fn provisioning_stamp(&self)->[u8;32]{self.state.nonce}
    #[cfg(feature="claude-windows-maintenance-lab")]
    pub(super) fn resume_provisioning(&mut self,expected:[u8;32],flush:impl FnOnce()->Result<(),Error>)
        ->Result<(),Error>{
        self.check()?;
        if self.state.phase!=Phase::Provisioning||self.state.nonce!=expected{return Err(Error::Uncertain);}
        flush()?;
        self.transition(Phase::Provisioning,Phase::Idle)
    }
    pub(super) fn open_idle(root:&Path)->Result<Self,Error>{
        let state=read(root)?.ok_or(Error::Missing)?;
        if state.phase!=Phase::Idle{return Err(Error::Busy);}
        let file=journal::private_options().read(true).write(true)
            .open(root.join(NAME)).map_err(|_|Error::Io)?;
        let mut guard=Self{root:root.to_owned(),file,state};
        guard.check()?;Ok(guard)
    }
    #[cfg(feature="claude-windows-maintenance-lab")]
    pub(super) fn require_idle_stamp(&mut self,expected:[u8;32])->Result<(),Error>{
        self.check()?;
        if self.state.phase!=Phase::Idle||self.state.nonce!=expected{return Err(Error::Uncertain);}
        Ok(())
    }
    pub(super) fn check(&mut self)->Result<(),Error>{
        let path=self.root.join(NAME);
        verify_open(&self.root,&path,&self.file)?;
        if self.file.metadata().map_err(|_|Error::Io)?.len()!=SIZE as u64{return Err(Error::Uncertain);}
        let mut raw=[0u8;SIZE];
        self.file.seek(SeekFrom::Start(0)).and_then(|_|self.file.read_exact(&mut raw))
            .map_err(|_|Error::Uncertain)?;
        if State::decode(&raw)?!=self.state||read(&self.root)?!=Some(self.state){
            return Err(Error::Uncertain);
        }
        verify_open(&self.root,&path,&self.file)
    }
    fn transition(&mut self,from:Phase,to:Phase)->Result<(),Error>{
        self.check()?;
        if self.state.phase!=from{return Err(Error::Uncertain);}
        self.write_state(State::fresh(to)?)
    }
    fn write_state(&mut self,next:State)->Result<(),Error>{
        self.file.seek(SeekFrom::Start(0)).and_then(|_|self.file.write_all(&next.encode()))
            .and_then(|()|self.file.sync_all()).map_err(|_|Error::Uncertain)?;
        self.state=next;self.check()
    }
    #[cfg(test)]
    pub(super) fn begin(&mut self)->Result<(),Error>{self.transition(Phase::Idle,Phase::Pending)}
    #[cfg(feature="claude-windows-maintenance-lab")]
    pub(super) fn begin_recoverable(&mut self,binding:[u8;8],uptime:u64)->Result<(),Error>{
        self.check()?;
        if self.state.phase!=Phase::Idle{return Err(Error::Uncertain);}
        self.write_state(State::recoverable(binding,uptime)?)
    }
    #[cfg(feature="claude-windows-maintenance-lab")]
    pub(super) fn open_recovery(root:&Path,binding:[u8;8],uptime:u64)->Result<Self,Error>{
        let state=read(root)?.ok_or(Error::Missing)?;
        if !state.prior_boot(binding,uptime){return Err(Error::Uncertain);}
        let file=journal::private_options().read(true).write(true)
            .open(root.join(NAME)).map_err(|_|Error::Io)?;
        let mut guard=Self{root:root.to_owned(),file,state};
        guard.check()?;Ok(guard)
    }
    #[cfg(feature="claude-windows-maintenance-lab")]
    pub(super) fn finish_recovery(&mut self,binding:[u8;8],uptime:u64)->Result<(),Error>{
        self.check()?;
        if !self.state.prior_boot(binding,uptime){return Err(Error::Uncertain);}
        self.finish()
    }
    pub(super) fn finish(&mut self)->Result<(),Error>{self.transition(Phase::Pending,Phase::Idle)}
}
// No automatic release on drop, even after a successful child exit.
#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests{
    use super::*;
    #[test]
    fn exact_record_and_corrupt_state(){
        for phase in [Phase::Idle,Phase::Pending,Phase::Provisioning]{
            let state=State{phase,nonce:[7;32],restart:false};let mut raw=state.encode();
            assert_eq!(State::decode(&raw).unwrap(),state);
            raw[20]^=1;assert!(State::decode(&raw).is_err());
        }
        assert!(State::decode(&[]).is_err());
    }
    #[cfg(feature="claude-windows-maintenance-lab")]
    #[test]
    fn restart_recovery_requires_same_binding_and_strictly_lower_uptime(){
        let state=State::recoverable([9;8],100_000).unwrap();
        assert_eq!(State::decode(&state.encode()).unwrap(),state);
        assert!(state.prior_boot([9;8],5000));
        assert!(!state.prior_boot([8;8],5000));
        assert!(!state.prior_boot([9;8],100_000));
        assert!(!state.prior_boot([9;8],99_999));
        let legacy=State{phase:Phase::Pending,nonce:[7;32],restart:false};
        assert!(!legacy.prior_boot([9;8],5000));
    }
    #[cfg(feature="claude-windows-maintenance-lab")]
    #[test]
    fn fixed_restart_recovery_retains_record_and_requires_new_sample(){
        let dir=tempfile::tempdir().unwrap();
        let root=std::fs::canonicalize(dir.path()).unwrap();
        let mut guard=Guard::provision(&root,||Ok(())).unwrap(); // fixture only
        guard.begin_recoverable([9;8],100_000).unwrap();drop(guard);
        assert!(Guard::open_recovery(&root,[9;8],100_000).is_err());
        let mut guard=Guard::open_recovery(&root,[9;8],5000).unwrap();
        assert!(guard.finish_recovery([9;8],100_000).is_err());
        assert_eq!(check_idle(&root),Err(Error::Busy));
        guard.finish_recovery([9;8],6000).unwrap();drop(guard);
        assert!(root.join(NAME).is_file());assert!(check_idle(&root).is_ok());
    }
    #[test]
    fn incomplete_provision_cannot_be_opened_idle(){
        let dir=tempfile::tempdir().unwrap();
        let root=std::fs::canonicalize(dir.path()).unwrap();
        assert!(Guard::provision(&root,||Err(Error::Uncertain)).is_err());
        assert_eq!(check_idle(&root),Err(Error::Uncertain));
        assert!(Guard::open_idle(&root).is_err());
    }
    #[cfg(feature="claude-windows-maintenance-lab")]
    #[test]
    fn interrupted_provision_requires_exact_record_and_successful_barrier(){
        let dir=tempfile::tempdir().unwrap();
        let root=std::fs::canonicalize(dir.path()).unwrap();
        assert!(Guard::provision(&root,||Err(Error::Io)).is_err());
        let mut guard=Guard::open_provisioning(&root).unwrap();
        let stamp=guard.provisioning_stamp();
        let mut other=stamp;other[0]^=1;
        assert!(guard.resume_provisioning(other,||Ok(())).is_err());
        assert!(guard.resume_provisioning(stamp,||Err(Error::Io)).is_err());
        assert_eq!(check_idle(&root),Err(Error::Uncertain));
        guard.resume_provisioning(stamp,||Ok(())).unwrap();
        drop(guard);
        assert!(check_idle(&root).is_ok());
        assert!(Guard::open_provisioning(&root).is_err());
    }
    #[test]
    fn pending_survives_owner_drop(){
        let dir=tempfile::tempdir().unwrap();
        let root=std::fs::canonicalize(dir.path()).unwrap();
        let mut guard=Guard::provision(&root,||Ok(())).unwrap(); // fixture only, not a real barrier
        guard.begin().unwrap();drop(guard);
        assert_eq!(check_idle(&root),Err(Error::Busy));
        assert!(Guard::open_idle(&root).is_err());
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod catalogue_integration_tests{
    use super::*;
    use super::super::{Catalog,Journal,StagingRecovery,STAGING};
    use ai_domain::OwnerId;
    use std::fs;

    fn owner()->OwnerId{OwnerId::parse("owner").unwrap()}
    fn fixture(root:&Path,phase:Phase,restart:bool){
        fs::write(root.join(NAME),State{phase,nonce:[7;32],restart}.encode()).unwrap();
    }
    #[test]
    fn fixed_record_blocks_catalog_and_staging_recovery(){
        let dir=tempfile::tempdir().unwrap();
        let root=fs::canonicalize(dir.path()).unwrap();
        let catalog=Catalog::open(Journal::open(&root).unwrap(),owner()).unwrap();
        fixture(&root,Phase::Pending,true);
        assert_eq!(catalog.accounts().unwrap_err(),Error::Busy);
        drop(catalog);
        assert!(matches!(Catalog::open(Journal::open(&root).unwrap(),owner()),Err(Error::Busy)));
        fs::write(root.join(STAGING),b"interrupted").unwrap();
        assert!(matches!(StagingRecovery::inspect(Journal::open(&root).unwrap(),owner()),Err(Error::Busy)));
        assert!(root.join(STAGING).is_file());
        assert!(root.join(NAME).is_file());
    }
    #[test]
    fn legacy_absence_idle_and_uncertain_records_are_distinct(){
        let dir=tempfile::tempdir().unwrap();
        let root=fs::canonicalize(dir.path()).unwrap();
        assert!(check_idle(&root).is_ok());
        fixture(&root,Phase::Idle,false);
        assert!(Catalog::open(Journal::open(&root).unwrap(),owner()).is_ok());
        fixture(&root,Phase::Pending,false);
        assert_eq!(check_idle(&root),Err(Error::Busy));
        fixture(&root,Phase::Provisioning,false);
        assert_eq!(check_idle(&root),Err(Error::Uncertain));
        fs::write(root.join(NAME),b"torn").unwrap();
        assert_eq!(check_idle(&root),Err(Error::Uncertain));
        assert!(matches!(Catalog::open(Journal::open(&root).unwrap(),owner()),Err(Error::Uncertain)));
    }
}
