#![cfg(feature = "sqlite-store")]
#![allow(clippy::unwrap_used,clippy::expect_used)]
use ai_context_engine::{self as c, selection::{self as s, checkpoint::Store,
    compaction::{Attempt,AttemptJournal,Trigger},sqlite_store::{SqliteStore,SCHEMA_PROPOSAL}}};
use ai_domain::{ConversationId,OwnerId,WorkspaceId};
use sqlx::{Connection,SqliteConnection};
use tokio::runtime::Runtime;
fn scope()->c::Scope{
    c::Scope{owner:OwnerId::parse("owner").unwrap(),workspace:WorkspaceId::parse("ws").unwrap(),
        project:None,conversation:ConversationId::parse("chat").unwrap()}
}
fn session()->s::Session{
    let l=c::Ledger::new(scope(),c::Binding{model:[1;32],tokenizer:[2;32],template_and_tools:[3;32]},
        c::Budget{window:100,output_reserve:10,margin:10},vec![]).unwrap();
    s::Session::new(l,[4;32],[5;32],1,vec![]).unwrap()
}
fn database()->(Runtime,SqliteConnection){
    let runtime=tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let mut connection=runtime.block_on(SqliteConnection::connect("sqlite::memory:")).unwrap();
    runtime.block_on(sqlx::raw_sql(SCHEMA_PROPOSAL).execute(&mut connection)).unwrap();
    (runtime,connection)
}
#[test]
fn sqlite_checkpoint_retains_history_and_rejects_stale_cas(){
    let (rt,mut conn)=database();let mut store=SqliteStore::new(&mut conn,&rt,scope(),true).unwrap();
    let mut session=session();
    let first=session.save_checkpoint(&mut store,None,c::Activity::Idle).unwrap();
    session.update_revision([4;32],[5;32],2,c::Activity::Idle).unwrap();
    let second=session.save_checkpoint(&mut store,Some(first),c::Activity::Idle).unwrap();
    assert_eq!(store.load(&scope()).unwrap().unwrap().head,second);
    assert_eq!(store.load_revision(&scope(),1).unwrap().unwrap().head,first);
    session.update_revision([4;32],[5;32],3,c::Activity::Idle).unwrap();
    assert_eq!(session.save_checkpoint(&mut store,Some(first),c::Activity::Idle),Err(c::Error::Stale));
    assert_eq!(session.save_checkpoint(&mut store,None,c::Activity::Idle),Err(c::Error::Stale));
    let mut other=scope();other.conversation=ConversationId::parse("other").unwrap();
    assert!(matches!(store.load(&other),Err(c::Error::Protected)));
}
fn attempt(revision:u64,turn:u64,trigger:Trigger)->Attempt{
    Attempt{scope:scope(),snapshot:[revision as u8;32],revision,turn,trigger,cooldown_turns:2}
}
#[test]
fn sqlite_attempt_journal_preserves_reservations_across_adapter_recreation(){
    let (rt,mut conn)=database();
    {
        let mut store=SqliteStore::new(&mut conn,&rt,scope(),true).unwrap();
        store.reserve(&attempt(1,1,Trigger::Automatic)).unwrap();
    }
    let mut store=SqliteStore::new(&mut conn,&rt,scope(),true).unwrap();
    assert_eq!(store.reserve(&attempt(1,1,Trigger::Manual)),Err(c::Error::Stale));
    assert_eq!(store.reserve(&attempt(2,2,Trigger::Automatic)),Err(c::Error::Stale));
    store.reserve(&attempt(2,3,Trigger::Automatic)).unwrap();
    assert_eq!(store.reserve(&attempt(3,2,Trigger::Manual)),Err(c::Error::Stale));
    store.reserve(&attempt(3,3,Trigger::Manual)).unwrap();
}
