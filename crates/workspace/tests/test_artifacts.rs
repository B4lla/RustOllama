use ai_workspace::sync::{Error,Hash,Lease,Node,Scope,remote_tests::{Artifact,Report,Start,Termination,artifacts::{Kind,Receiver,MAX_CHUNK}}};
use sha2::{Digest,Sha256};
fn hash(bytes:&[u8])->Hash{Sha256::digest(bytes).into()}
fn start()->Start{
    Start{lease:Lease{scope:Scope{workspace:[1;32],project:[2;32],policy:[3;32],epoch:[4;32]},
        node:Node{id:[5;32],epoch:[6;32]},incarnation:1,job:"job".into(),revision:[7;32],
        sequence:1,fence:1,deadline_ms:100,logical_bytes:3},
        profile:[8;32],environment:[9;32],environment_evidence:[10;32]}
}
fn report(start:&Start,logs:Option<&[u8]>)->Report{
    Report{start:start.clone(),evidence:[11;32],termination:Termination::Exit(0),duration_ms:1,
        counts:None,logs:logs.map(|bytes|Artifact{sha256:hash(bytes),bytes:bytes.len() as u64}),
        junit:None,coverage:None}
}
#[test]
fn exact_replay_resume_and_scoped_read()->Result<(),Error>{
    let s=start();
    let mut receiver=Receiver::new(&s,true)?;
    receiver.begin(&s,Kind::Logs,true)?;
    assert_eq!(receiver.append(&s,Kind::Logs,0,b"ab",hash(b"ab"),true)?,2);
    assert_eq!(receiver.append(&s,Kind::Logs,0,b"ab",hash(b"ab"),true)?,2);
    assert_eq!(receiver.append(&s,Kind::Logs,1,b"xx",hash(b"xx"),true),Err(Error::Conflict));
    assert_eq!(receiver.append(&s,Kind::Logs,3,b"d",hash(b"d"),true),Err(Error::Stale));
    assert_eq!(receiver.append(&s,Kind::Logs,2,b"cd",hash(b"bad"),true),Err(Error::Evidence));
    assert_eq!(receiver.offset(&s,Kind::Logs,true)?,2);
    assert_eq!(receiver.append(&s,Kind::Logs,2,b"cd",hash(b"cd"),true)?,4);
    let package=receiver.seal(&report(&s,Some(b"abcd")),true)?;
    assert_eq!(package.read(&s,Kind::Logs,1,2,true)?,b"bc");
    let mut wrong=s.clone();wrong.lease.fence+=1;
    assert_eq!(package.read(&wrong,Kind::Logs,0,1,true),Err(Error::Scope));
    assert_eq!(package.read(&s,Kind::Logs,0,1,false),Err(Error::Scope));
    Ok(())
}
#[test]
fn rejects_missing_extra_and_wrong_digest()->Result<(),Error>{
    let s=start();
    let receiver=Receiver::new(&s,true)?;
    assert!(matches!(receiver.seal(&report(&s,Some(b"")),true),Err(Error::Evidence)));
    let mut receiver=Receiver::new(&s,true)?;
    receiver.begin(&s,Kind::Logs,true)?;
    assert!(matches!(receiver.seal(&report(&s,None),true),Err(Error::Evidence)));
    let mut receiver=Receiver::new(&s,true)?;
    receiver.begin(&s,Kind::Logs,true)?;
    receiver.append(&s,Kind::Logs,0,b"ab",hash(b"ab"),true)?;
    assert!(matches!(receiver.seal(&report(&s,Some(b"xx")),true),Err(Error::Evidence)));
    Ok(())
}
#[test]
fn aggregate_output_limit_across_streams()->Result<(),Error>{
    let s=start();
    let mut receiver=Receiver::new(&s,true)?;
    let bytes=vec![42;MAX_CHUNK];
    let digest=hash(&bytes);
    for kind in [Kind::Logs,Kind::Junit]{
        receiver.begin(&s,kind,true)?;
        for n in 0..64{
            receiver.append(&s,kind,(n*MAX_CHUNK) as u64,&bytes,digest,true)?;
        }
    }
    receiver.begin(&s,Kind::Coverage,true)?;
    assert_eq!(receiver.append(&s,Kind::Coverage,0,b"x",hash(b"x"),true),Err(Error::Limit));
    assert_eq!(receiver.offset(&s,Kind::Coverage,true)?,0);
    Ok(())
}
