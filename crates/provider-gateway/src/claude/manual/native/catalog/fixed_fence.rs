//! Read-side integration of the #24 fixed native Windows session fence.
//! Record decoder and idle semantics from 65c6133; the writer and recovery
//! remain owned by the native controller until its ACL/lease dependencies
//! are reconciled. This module must never create, clear or repair a fence.
use super::{Error,read_bounded};
use sha2::{Digest,Sha256};
use std::path::Path;

pub(super) const NAME:&str="claude-external-state-v2";
const MAGIC:&[u8;8]=b"RCLFv2\0\0";
const RESTART_MAGIC:&[u8;8]=b"RCLFv3\0\0";
const SIZE:usize=8+1+32+32;
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(super) enum Phase{Idle,Pending,Provisioning}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
struct State{phase:Phase,nonce:[u8;32],restart:bool}
impl State{
    #[cfg(test)]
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

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests{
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
