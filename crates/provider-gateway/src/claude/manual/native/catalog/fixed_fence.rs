//! Windows external-session fence with stable, preprovisioned file name.
//! No directory-entry mutations during a normal user session. Provisioning
//! requires the offline volume barrier before Idle may be published.
//! A torn, missing or unexpected record never authorizes the fixed route.
use super::{Error,journal,read_bounded,verify_open};
use sha2::{Digest,Sha256};
use std::{fs::File,io::{Read,Seek,SeekFrom,Write},path::{Path,PathBuf}};

pub(super) const NAME:&str="claude-external-state-v2";
const MAGIC:&[u8;8]=b"RCLFv2\0\0";
const SIZE:usize=8+1+32+32;
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(super) enum Phase{Idle,Pending,Provisioning}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
struct State{phase:Phase,nonce:[u8;32]}
impl State{
    fn fresh(phase:Phase)->Result<Self,Error>{
        let mut nonce=[0u8;32];getrandom::fill(&mut nonce).map_err(|_|Error::Io)?;
        if nonce==[0;32]{return Err(Error::Uncertain);}
        Ok(Self{phase,nonce})
    }
    fn encode(self)->[u8;SIZE]{
        let mut raw=[0u8;SIZE];raw[..8].copy_from_slice(MAGIC);
        raw[8]=match self.phase{Phase::Idle=>0,Phase::Pending=>1,Phase::Provisioning=>2};
        raw[9..41].copy_from_slice(&self.nonce);
        let digest=Sha256::digest(&raw[..41]);raw[41..].copy_from_slice(&digest);raw
    }
    fn decode(raw:&[u8])->Result<Self,Error>{
        if raw.len()!=SIZE||&raw[..8]!=MAGIC{return Err(Error::Uncertain);}
        let phase=match raw[8]{0=>Phase::Idle,1=>Phase::Pending,2=>Phase::Provisioning,_=>return Err(Error::Uncertain)};
        let nonce:[u8;32]=raw[9..41].try_into().map_err(|_|Error::Uncertain)?;
        if nonce==[0;32]||Sha256::digest(&raw[..41])[..]!=raw[41..]{return Err(Error::Uncertain);}
        Ok(Self{phase,nonce})
    }
}
fn read(root:&Path)->Result<Option<State>,Error>{
    read_bounded(root,&root.join(NAME))?.map(|raw|State::decode(&raw)).transpose()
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
    pub(super) fn provision(root:&Path,flush:impl FnOnce()->Result<(),Error>)->Result<Self,Error>{
        let path=root.join(NAME);
        let state=State::fresh(Phase::Provisioning)?;
        let mut file=journal::private_options().read(true).write(true).create_new(true)
            .open(&path).map_err(|_|Error::Io)?;
        verify_open(root,&path,&file)?;
        file.write_all(&state.encode()).and_then(|()|file.sync_all()).map_err(|_|Error::Uncertain)?;
        let mut guard=Self{root:root.to_owned(),file,state};
        guard.check()?;
        // Directory-entry barrier must succeed before the first Idle write.
        // On interruption the provisioning state remains non-admissible.
        flush()?;
        guard.transition(Phase::Provisioning,Phase::Idle)?;
        Ok(guard)
    }
    pub(super) fn open_idle(root:&Path)->Result<Self,Error>{
        let state=read(root)?.ok_or(Error::Missing)?;
        if state.phase!=Phase::Idle{return Err(Error::Busy);}
        let file=journal::private_options().read(true).write(true)
            .open(root.join(NAME)).map_err(|_|Error::Io)?;
        let mut guard=Self{root:root.to_owned(),file,state};
        guard.check()?;Ok(guard)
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
        let next=State::fresh(to)?;
        self.file.seek(SeekFrom::Start(0)).and_then(|_|self.file.write_all(&next.encode()))
            .and_then(|()|self.file.sync_all()).map_err(|_|Error::Uncertain)?;
        self.state=next;self.check()
    }
    pub(super) fn begin(&mut self)->Result<(),Error>{self.transition(Phase::Idle,Phase::Pending)}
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
            let state=State{phase,nonce:[7;32]};let mut raw=state.encode();
            assert_eq!(State::decode(&raw).unwrap(),state);
            raw[20]^=1;assert!(State::decode(&raw).is_err());
        }
        assert!(State::decode(&[]).is_err());
    }
    #[test]
    fn incomplete_provision_cannot_be_opened_idle(){
        let dir=tempfile::tempdir().unwrap();
        let root=std::fs::canonicalize(dir.path()).unwrap();
        assert!(Guard::provision(&root,||Err(Error::Uncertain)).is_err());
        assert_eq!(check_idle(&root),Err(Error::Uncertain));
        assert!(Guard::open_idle(&root).is_err());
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
