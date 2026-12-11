//! Versioned candidate identity for explicitly configured Linux block-backed
//! CAS directories. Pure derivation, NOT an OS observation or authorization.
//! The caller must verify UUID, device and directory using the live OS.
use sha2::{Digest,Sha256};
use std::path::Path;
use std::os::unix::ffi::OsStrExt;
use crate::{Error,Result,versioned_tags::Identity};
type Hash=[u8;32];
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub struct Derived{pub identity:Identity,pub volume:Hash,pub locator:Hash}
pub fn valid_uuid(uuid:&str)->bool{
    (4..=128).contains(&uuid.len())&&uuid.bytes().all(|b|b.is_ascii_alphanumeric()||b==b'-')
        &&uuid.bytes().any(|b|b.is_ascii_alphanumeric())
}
fn field(h:&mut Sha256,b:&[u8]){h.update((b.len() as u64).to_le_bytes());h.update(b);}
pub fn derive(owner:&str,library:Hash,uuid:&str,root:&Path,inode:u64)->Result<Derived>{
    if owner.is_empty()||owner.len()>128||owner.chars().any(char::is_control)
        ||library==[0;32]||!valid_uuid(uuid)||!root.is_absolute()||inode==0{return Err(Error::Integrity);}
    let mut h=Sha256::new();h.update(b"f17-linux-owner-v1");field(&mut h,owner.as_bytes());let owner=h.finalize().into();
    let mut h=Sha256::new();h.update(b"f17-linux-block-volume-v1");field(&mut h,uuid.as_bytes());let volume:Hash=h.finalize().into();
    let mut h=Sha256::new();h.update(b"f17-linux-cas-locator-v1");h.update(volume);
    field(&mut h,root.as_os_str().as_bytes());h.update(inode.to_le_bytes());let locator=h.finalize().into();
    Ok(Derived{identity:Identity{owner,library},volume,locator})
}
#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests{
    use super::*;
    #[test]
    fn exact_identity_and_input_rejection(){
        let a=derive("alice",[1;32],"ABCD-1234",Path::new("/private/a"),42).expect("fixture");
        let b=derive("alice",[1;32],"ABCD-1234",Path::new("/private/b"),42).expect("fixture");
        assert_eq!(a.volume,b.volume);assert_ne!(a.locator,b.locator);
        assert!(derive("alice",[1;32],"../device",Path::new("/private/a"),42).is_err());
        assert!(derive("alice",[1;32],"ABCD-1234",Path::new("relative"),42).is_err());
        assert!(derive("alice",[0;32],"ABCD-1234",Path::new("/private/a"),42).is_err());
    }
}
