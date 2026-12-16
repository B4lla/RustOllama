//! Read endpoint PIDs/session IDs directly from the actual Windows pipe.
//! interprocess 2.2.3 provides safe query-only wrappers on an owned duplicate.
//! Never register another IOCP, read, write, flush, disconnect, impersonate
//! or change the mode of the original Tokio transport.
use super::{Error,principal::Principal};
use crate::claude::manual::ProcessRef;
use interprocess::os::windows::named_pipe::{DuplexPipeStream,pipe_mode::Bytes};
use std::os::windows::io::{AsHandle,OwnedHandle};

#[derive(Debug,Clone,Copy,PartialEq,Eq)]
struct Endpoints{server:u32,client:u32,server_session:u32,client_session:u32}
fn observe<H:AsHandle>(handle:&H,server:bool)->Result<Endpoints,Error>{
    // std::BorrowedHandle creates a noninheritable same-access duplicate.
    // The pinned synchronous wrapper's TryFrom only reads GetNamedPipeInfo
    // and constructs an inline owner; it never does overlapped IO.
    let duplicate=handle.as_handle().try_clone_to_owned().map_err(|_|Error::Io)?;
    let query=DuplexPipeStream::<Bytes>::try_from(duplicate).map_err(|_|Error::Identity)?;
    // Imported handles default to a possible pending flush in interprocess.
    // We never send anything on this duplicate. Disarm limbo immediately.
    query.assume_flushed();
    let result=(||{
        if query.is_server()!=server{return Err(Error::Identity);}
        Ok(Endpoints{
            server:query.server_process_id().map_err(|_|Error::Identity)?,
            client:query.client_process_id().map_err(|_|Error::Identity)?,
            server_session:query.server_session_id().map_err(|_|Error::Identity)?,
            client_session:query.client_session_id().map_err(|_|Error::Identity)?,
        })
    })();
    // Recover the duplicate as an OwnedHandle before returning even on a
    // failed query. No split/clone of the wrapper, so it remains inline.
    // This avoids the pipe wrapper's server-side disconnect/drop behavior.
    match OwnedHandle::try_from(query){
        Ok(duplicate)=>drop(duplicate),
        Err(query)=>{query.evade_limbo();return Err(Error::Uncertain);}
    }
    result
}
fn validate(e:Endpoints,server:bool,local_pid:u32,session:u32,expected:u32)->Result<(),Error>{
    let (own,other)=if server{(e.server,e.client)}else{(e.client,e.server)};
    if own==0||other==0||own==other||own!=local_pid||other!=expected||
        session==0||e.server_session!=session||e.client_session!=session{
        return Err(Error::Identity);
    }
    Ok(())
}
/// Compare both OS-reported sides and same interactive logon session before
/// and after token/process verification. The expected ProcessRef must come
/// from the trusted launcher. No connection is admitted just because its
/// client/server has the same SID, or because it supplies a PID.
pub fn verify<H:AsHandle>(handle:&H,server:bool,principal:&Principal,expected:&ProcessRef)->Result<(),Error>{
    principal.recheck()?;
    let before=observe(handle,server)?;
    validate(before,server,std::process::id(),principal.session(),expected.pid)?;
    principal.verify_process(expected)?;
    if observe(handle,server)?!=before{return Err(Error::Identity);}
    principal.recheck()
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn exact_end_roles_processes_and_sessions_only(){
        let e=Endpoints{server:5,client:7,server_session:3,client_session:3};
        assert!(validate(e,true,5,3,7).is_ok());
        assert!(validate(e,false,7,3,5).is_ok());
        assert!(validate(e,true,7,3,5).is_err());
        assert!(validate(e,true,5,3,9).is_err());
        assert!(validate(e,false,7,4,5).is_err());
        assert!(validate(Endpoints{client_session:4,..e},true,5,3,7).is_err());
        assert!(validate(Endpoints{client:5,..e},true,5,3,5).is_err());
        assert!(validate(Endpoints{client:0,..e},true,5,3,0).is_err());
    }
}
