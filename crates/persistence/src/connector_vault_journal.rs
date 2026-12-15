//! F17 metadata-only journal for OS credential custody. No token, raw
//! account identifier, OS call, network, automatic recovery or grant.
//! The authenticated host holds a single-writer fence across journal and
//! OS effects; SQL and OS cannot share a transaction.
use crate::{Instance,StoreError};
use sqlx::{Sqlite,Transaction};
pub type Hash=[u8;32];
const MAX_ROWS:usize=4096;
const MAX_TTL:u64=60_000;
#[derive(Debug)]
pub enum Error{Denied,Unsupported,Invalid,Stale,Capacity,Expired,Store(StoreError)}
impl From<sqlx::Error> for Error{fn from(e:sqlx::Error)->Self{Self::Store(StoreError::Sql(e))}}
type Result<T>=std::result::Result<T,Error>;
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
#[repr(i64)]
pub enum Operation{Park=1,Take=3,Erase=4}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
#[repr(i64)]
pub enum State{Parking=1,Parked=2,Taking=3,Erasing=4,Uncertain=5,Retired=6}
impl State{
    fn parse(n:i64)->Result<Self>{match n{1=>Ok(Self::Parking),2=>Ok(Self::Parked),3=>Ok(Self::Taking),
        4=>Ok(Self::Erasing),5=>Ok(Self::Uncertain),6=>Ok(Self::Retired),_=>Err(Error::Invalid)}}
    fn pending(self)->bool{matches!(self,Self::Parking|Self::Taking|Self::Erasing)}
}
impl Operation{
    fn pending(self)->State{match self{Self::Park=>State::Parking,Self::Take=>State::Taking,Self::Erase=>State::Erasing}}
}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub struct Intent{
    pub slot:Hash,pub locator:Hash,pub record:Hash,pub request:Hash,pub operation:Operation,
    pub issued_ms:u64,pub deadline_ms:u64,pub token_expires_ms:u64,
}
fn int(n:u64)->Result<i64>{i64::try_from(n).map_err(|_|Error::Capacity)}
fn positive(n:i64)->Result<u64>{if n<=0{Err(Error::Invalid)}else{Ok(n as u64)}}
fn digest(v:Vec<u8>)->Result<Hash>{let h:Hash=v.try_into().map_err(|_|Error::Invalid)?;if h==[0;32]{Err(Error::Invalid)}else{Ok(h)}}
impl Intent{
    fn valid(&self,now:u64)->Result<()>{
        if [self.slot,self.locator,self.record,self.request].contains(&[0;32])||self.issued_ms==0||self.token_expires_ms==0
            ||self.deadline_ms.checked_sub(self.issued_ms).is_none_or(|d|d==0||d>MAX_TTL)
            ||(self.operation!=Operation::Erase&&self.deadline_ms>self.token_expires_ms){return Err(Error::Invalid);}
        for n in [self.issued_ms,self.deadline_ms,self.token_expires_ms,now]{int(n)?;}
        if now<self.issued_ms||now>=self.deadline_ms{return Err(Error::Expired);}Ok(())
    }
}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub struct Snapshot{
    pub locator:Hash,pub slot:Hash,pub record:Hash,pub request:Hash,pub revision:u64,pub state:State,
    pub issued_ms:u64,pub deadline_ms:u64,pub token_expires_ms:u64,pub observed_ms:u64,
}
impl Snapshot{
    fn correlates(&self,i:&Intent)->bool{
        self.locator==i.locator&&self.slot==i.slot&&self.record==i.record&&self.request==i.request
            &&self.state==i.operation.pending()&&self.issued_ms==i.issued_ms&&self.deadline_ms==i.deadline_ms
            &&self.token_expires_ms==i.token_expires_ms
    }
}
/// Non-serializable trusted host receipt. It is not a grant and can be
/// stale after restart. Check the persisted row before dispatch.
pub struct Fence{uid:u32,owner:String,intent:Intent,revision:u64}
impl Fence{pub fn intent(&self)->&Intent{&self.intent}pub fn revision(&self)->u64{self.revision}}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum Outcome{Acknowledged,Unknown}
type Row=(Vec<u8>,Vec<u8>,Vec<u8>,Vec<u8>,i64,i64,i64,i64,i64,i64);
fn decode(row:Row)->Result<Snapshot>{
    let(l,s,r,q,v,state,i,d,e,o)=row;
    let x=Snapshot{locator:digest(l)?,slot:digest(s)?,record:digest(r)?,request:digest(q)?,revision:positive(v)?,
        state:State::parse(state)?,issued_ms:positive(i)?,deadline_ms:positive(d)?,token_expires_ms:positive(e)?,observed_ms:positive(o)?};
    if x.observed_ms<x.issued_ms||x.deadline_ms.checked_sub(x.issued_ms).is_none_or(|n|n==0||n>MAX_TTL)
        ||(matches!(x.state,State::Parking|State::Taking|State::Parked)&&x.deadline_ms>x.token_expires_ms){return Err(Error::Invalid);}
    Ok(x)
}
async fn owner(tx:&mut Transaction<'_,Sqlite>,uid:u32)->Result<String>{
    let id:Option<String>=sqlx::query_scalar("SELECT owner_id FROM local_owner WHERE linux_uid=?")
        .bind(i64::from(uid)).fetch_optional(&mut **tx).await?;
    let id=id.ok_or(Error::Denied)?;
    let n:i64=sqlx::query_scalar("SELECT count(*) FROM sqlite_schema WHERE (type='table' AND name IN ('connector_vault_custody','connector_vault_intent_history')) OR (type='index' AND name='connector_vault_active_slot') OR (type='trigger' AND name IN ('connector_vault_custody_insert_guard','connector_vault_custody_update_guard','connector_vault_custody_delete_guard','connector_vault_intent_insert_guard','connector_vault_intent_update_guard','connector_vault_intent_delete_guard'))")
        .fetch_one(&mut **tx).await?;
    match n{9=>Ok(id),0=>Err(Error::Unsupported),_=>Err(Error::Invalid)}
}
async fn read(tx:&mut Transaction<'_,Sqlite>,owner:&str,l:Hash)->Result<Option<Snapshot>>{
    let row:Option<Row>=sqlx::query_as("SELECT locator,slot,record,request,revision,state,issued_ms,deadline_ms,token_expires_ms,observed_ms FROM connector_vault_custody WHERE owner_id=? AND locator=?")
        .bind(owner).bind(l.as_slice()).fetch_optional(&mut **tx).await?;
    row.map(decode).transpose()
}
async fn rows(tx:&mut Transaction<'_,Sqlite>,owner:&str)->Result<Vec<Snapshot>>{
    let rows:Vec<Row>=sqlx::query_as("SELECT locator,slot,record,request,revision,state,issued_ms,deadline_ms,token_expires_ms,observed_ms FROM connector_vault_custody WHERE owner_id=? ORDER BY locator LIMIT 4097")
        .bind(owner).fetch_all(&mut **tx).await?;
    if rows.len()>MAX_ROWS{return Err(Error::Capacity);}rows.into_iter().map(decode).collect()
}
async fn transition(tx:&mut Transaction<'_,Sqlite>,owner:&str,x:&Snapshot,state:State,now:u64)->Result<()>{
    let next=x.revision.checked_add(1).ok_or(Error::Capacity)?;
    let n=sqlx::query("UPDATE connector_vault_custody SET revision=?,state=?,observed_ms=? WHERE owner_id=? AND locator=? AND revision=? AND request=? AND state=?")
        .bind(int(next)?).bind(state as i64).bind(int(now)?).bind(owner).bind(x.locator.as_slice())
        .bind(int(x.revision)?).bind(x.request.as_slice()).bind(x.state as i64).execute(&mut **tx).await?.rows_affected();
    if n!=1{return Err(Error::Stale);}Ok(())
}
impl Instance{
    /// Trusted host only. Locators are not intended for UI/export/backup.
    pub async fn vault_custody_records(&self,uid:u32,authorized:bool)->Result<Vec<Snapshot>>{
        if !authorized{return Err(Error::Denied);}
        let mut tx=self.pool.begin().await?;let owner=owner(&mut tx,uid).await?;
        let result=rows(&mut tx,&owner).await?;tx.commit().await?;Ok(result)
    }
    /// Commit an exact pending operation BEFORE entering OS credential API.
    /// expected=0 for fresh locator, otherwise exact current revision.
    /// Host separately verifies current account binding and user approval.
    pub async fn begin_vault_custody(&mut self,uid:u32,i:Intent,expected:u64,now:u64,authorized:bool)->Result<Fence>{
        if !authorized{return Err(Error::Denied);}
        i.valid(now)?;let mut tx=self.pool.begin().await?;let owner=owner(&mut tx,uid).await?;
        let prior=read(&mut tx,&owner,i.locator).await?;
        if prior.map_or(0,|x|x.revision)!=expected{return Err(Error::Stale);}
        match (i.operation,prior){
            (Operation::Park,None)=>{
                let n:i64=sqlx::query_scalar("SELECT count(*) FROM connector_vault_custody WHERE owner_id=? AND slot=? AND state<>6")
                    .bind(&owner).bind(i.slot.as_slice()).fetch_one(&mut *tx).await?;
                if n!=0{return Err(Error::Denied);}
            },
            (op,Some(x)) if op!=Operation::Park=>{
                if x.slot!=i.slot||x.record!=i.record||x.token_expires_ms!=i.token_expires_ms||i.issued_ms<x.observed_ms
                    ||!(x.state==State::Parked||(op==Operation::Erase&&x.state==State::Uncertain)){
                    return Err(Error::Denied);
                }
            },
            _=>return Err(Error::Denied),
        }
        let history=sqlx::query("INSERT INTO connector_vault_intent_history(owner_id,request,locator,operation) VALUES(?,?,?,?) ON CONFLICT DO NOTHING")
            .bind(&owner).bind(i.request.as_slice()).bind(i.locator.as_slice()).bind(i.operation as i64)
            .execute(&mut *tx).await?.rows_affected();
        if history!=1{return Err(Error::Stale);}
        let revision=expected.checked_add(1).ok_or(Error::Capacity)?;
        let n=if prior.is_none(){
            sqlx::query("INSERT INTO connector_vault_custody(owner_id,locator,slot,record,revision,state,request,issued_ms,deadline_ms,token_expires_ms,observed_ms) VALUES(?,?,?,?,1,1,?,?,?,?,?)")
                .bind(&owner).bind(i.locator.as_slice()).bind(i.slot.as_slice()).bind(i.record.as_slice()).bind(i.request.as_slice())
                .bind(int(i.issued_ms)?).bind(int(i.deadline_ms)?).bind(int(i.token_expires_ms)?).bind(int(now)?)
                .execute(&mut *tx).await?.rows_affected()
        }else{
            sqlx::query("UPDATE connector_vault_custody SET revision=?,state=?,request=?,issued_ms=?,deadline_ms=?,observed_ms=? WHERE owner_id=? AND locator=? AND revision=?")
                .bind(int(revision)?).bind(i.operation.pending() as i64).bind(i.request.as_slice()).bind(int(i.issued_ms)?)
                .bind(int(i.deadline_ms)?).bind(int(now)?).bind(&owner).bind(i.locator.as_slice()).bind(int(expected)?)
                .execute(&mut *tx).await?.rows_affected()
        };
        if n!=1{return Err(Error::Stale);}tx.commit().await?;Ok(Fence{uid,owner,intent:i,revision})
    }
    /// Call immediately before dispatch, while holding host exclusivity.
    /// Even a positive result is not authentication or a broker approval.
    pub async fn vault_fence_live(&self,uid:u32,f:&Fence,i:&Intent,now:u64,authorized:bool)->Result<bool>{
        if !authorized||uid!=f.uid||i!=&f.intent{return Err(Error::Denied);}
        i.valid(now)?;
        let mut tx=self.pool.begin().await?;let owner=owner(&mut tx,uid).await?;
        if owner!=f.owner{return Err(Error::Denied);}
        let ok=read(&mut tx,&owner,i.locator).await?.is_some_and(|x|x.revision==f.revision&&x.correlates(i)&&now>=x.observed_ms);
        tx.commit().await?;Ok(ok)
    }
    /// Acknowledgement means verified OS readback/absence, never remote
    /// revocation. A late acknowledgement is conservatively uncertain.
    /// On successful Take the host must not expose the token before commit.
    pub async fn settle_vault_custody(&mut self,uid:u32,f:Fence,outcome:Outcome,now:u64,authorized:bool)->Result<State>{
        if !authorized||uid!=f.uid{return Err(Error::Denied);}
        int(now)?;let mut tx=self.pool.begin().await?;let owner=owner(&mut tx,uid).await?;
        if owner!=f.owner{return Err(Error::Denied);}
        let x=read(&mut tx,&owner,f.intent.locator).await?.ok_or(Error::Stale)?;
        if x.revision!=f.revision||!x.correlates(&f.intent)||now<x.observed_ms{return Err(Error::Stale);}
        let state=if outcome==Outcome::Acknowledged&&now<x.deadline_ms{
            if f.intent.operation==Operation::Park{State::Parked}else{State::Retired}
        }else{State::Uncertain};
        transition(&mut tx,&owner,&x,state,now).await?;tx.commit().await?;Ok(state)
    }
    /// Startup reconciliation after exclusive authority proves no effect
    /// remains in flight. All pending intents become uncertain, never
    /// acknowledged; no automatic read/delete/restore. Old fences die.
    pub async fn quarantine_vault_pending(&mut self,uid:u32,now:u64,host_quiescent:bool)->Result<usize>{
        if !host_quiescent{return Err(Error::Denied);}
        int(now)?;let mut tx=self.pool.begin().await?;let owner=owner(&mut tx,uid).await?;
        let items=rows(&mut tx,&owner).await?;let mut count=0;
        for x in items.iter().filter(|x|x.state.pending()){
            if now<x.observed_ms{return Err(Error::Stale);}
            transition(&mut tx,&owner,x,State::Uncertain,now).await?;count+=1;
        }
        tx.commit().await?;Ok(count)
    }
    /// Manifest/policy/owner invalidation after host has withdrawn tools
    /// and drained effects. Do not lose locator; only Erase can follow.
    pub async fn invalidate_vault_slot(&mut self,uid:u32,slot:Hash,now:u64,host_quiescent:bool)->Result<usize>{
        self.invalidate_vault_slots(uid,None,&[slot],now,host_quiescent).await
    }
    /// Atomic restrictive transition for exact host-resolved stable slots.
    /// The caller must establish complete account inventory and quiescence;
    /// this function cannot discover bindings from opaque slot hashes.
    /// No locator is erased and no pending OS effect is acknowledged.
    pub async fn invalidate_vault_slots(&mut self,uid:u32,expected_owner:Option<&str>,slots:&[Hash],
        now:u64,host_quiescent:bool)->Result<usize>{
        if !host_quiescent||now==0||slots.len()>MAX_ROWS{return Err(Error::Denied);}
        let unique:std::collections::BTreeSet<_>=slots.iter().copied().collect();
        if unique.len()!=slots.len()||unique.contains(&[0;32]){return Err(Error::Invalid);}
        int(now)?;let mut tx=self.pool.begin().await?;let owner=owner(&mut tx,uid).await?;
        if expected_owner.is_some_and(|id|id!=owner){return Err(Error::Denied);}
        let items=rows(&mut tx,&owner).await?;let mut count=0;
        for x in items.iter().filter(|x|unique.contains(&x.slot)&&(x.state.pending()||x.state==State::Parked)){
            if now<x.observed_ms{return Err(Error::Stale);}
            transition(&mut tx,&owner,x,State::Uncertain,now).await?;count+=1;
        }
        let current=rows(&mut tx,&owner).await?;
        if current.iter().any(|x|unique.contains(&x.slot)&&(x.state.pending()||x.state==State::Parked)){
            return Err(Error::Stale);
        }
        tx.commit().await?;Ok(count)
    }
}
#[cfg(test)]
#[allow(clippy::unwrap_used,clippy::expect_used)]
mod tests{
    use super::*;
    use ai_domain::OwnerId;
    async fn fixture(d:&tempfile::TempDir,install:bool)->Instance{
        #[cfg(unix)]{std::fs::set_permissions(d.path(),fs_permissions()).unwrap();}
        let mut db=Instance::initialize(d.path()).await.unwrap();db.bind_local_owner(42,&OwnerId::parse("alice").unwrap()).await.unwrap();
        if install{sqlx::raw_sql(include_str!("../../../docs/evidence/f17-vault-journal/schema.sql")).execute(&db.pool).await.unwrap();}
        db
    }
    #[cfg(unix)]
    fn fs_permissions()->std::fs::Permissions{use std::os::unix::fs::PermissionsExt;std::fs::Permissions::from_mode(0o700)}
    fn intent(op:Operation,request:u8,issued:u64)->Intent{Intent{slot:[1;32],locator:[2;32],record:[3;32],request:[request;32],
        operation:op,issued_ms:issued,deadline_ms:issued+1000,token_expires_ms:100_000}}
    #[tokio::test]
    async fn park_take_and_replay_fence(){
        let d=tempfile::tempdir().unwrap();let mut db=fixture(&d,true).await;
        let i=intent(Operation::Park,4,10);let f=db.begin_vault_custody(42,i,0,10,true).await.unwrap();
        assert!(db.vault_fence_live(42,&f,&i,11,true).await.unwrap());
        let mut other=i;other.record=[9;32];assert!(db.vault_fence_live(42,&f,&other,11,true).await.is_err());
        assert_eq!(db.settle_vault_custody(42,f,Outcome::Acknowledged,11,true).await.unwrap(),State::Parked);
        let i=intent(Operation::Take,5,12);let f=db.begin_vault_custody(42,i,2,12,true).await.unwrap();
        assert_eq!(db.settle_vault_custody(42,f,Outcome::Acknowledged,13,true).await.unwrap(),State::Retired);
        assert!(db.begin_vault_custody(42,i,4,14,true).await.is_err());
        assert_eq!(db.vault_custody_records(42,true).await.unwrap()[0].revision,4);
    }
    #[tokio::test]
    async fn crash_unknown_only_allows_erase(){
        let d=tempfile::tempdir().unwrap();let mut db=fixture(&d,true).await;
        let i=intent(Operation::Park,4,10);let f=db.begin_vault_custody(42,i,0,10,true).await.unwrap();
        assert_eq!(db.quarantine_vault_pending(42,11,true).await.unwrap(),1);
        assert!(!db.vault_fence_live(42,&f,&i,12,true).await.unwrap());
        assert!(db.settle_vault_custody(42,f,Outcome::Acknowledged,12,true).await.is_err());
        assert!(db.begin_vault_custody(42,intent(Operation::Take,5,12),2,12,true).await.is_err());
        let e=intent(Operation::Erase,6,12);let f=db.begin_vault_custody(42,e,2,12,true).await.unwrap();
        assert_eq!(db.settle_vault_custody(42,f,Outcome::Unknown,13,true).await.unwrap(),State::Uncertain);
        assert!(db.begin_vault_custody(42,e,4,14,true).await.is_err());
        let f=db.begin_vault_custody(42,intent(Operation::Erase,7,14),4,14,true).await.unwrap();
        assert_eq!(db.settle_vault_custody(42,f,Outcome::Acknowledged,15,true).await.unwrap(),State::Retired);
    }
    #[tokio::test]
    async fn duplicate_slot_and_late_ack_blocked(){
        let d=tempfile::tempdir().unwrap();let mut db=fixture(&d,true).await;
        let i=intent(Operation::Park,4,10);let f=db.begin_vault_custody(42,i,0,10,true).await.unwrap();
        let mut j=intent(Operation::Park,5,11);j.locator=[8;32];
        assert!(db.begin_vault_custody(42,j,0,11,true).await.is_err());
        assert_eq!(db.settle_vault_custody(42,f,Outcome::Acknowledged,1010,true).await.unwrap(),State::Uncertain);
        j.issued_ms=1011;j.deadline_ms=2011;assert!(db.begin_vault_custody(42,j,0,1011,true).await.is_err());
    }
    #[tokio::test]
    async fn installation_slot_fence_is_atomic_and_does_not_release_locators(){
        let d=tempfile::tempdir().unwrap();let mut db=fixture(&d,true).await;
        let a=intent(Operation::Park,4,10);
        let f=db.begin_vault_custody(42,a,0,10,true).await.unwrap();
        db.settle_vault_custody(42,f,Outcome::Acknowledged,11,true).await.unwrap();
        let mut b=intent(Operation::Park,5,20);b.slot=[6;32];b.locator=[7;32];
        let f=db.begin_vault_custody(42,b,0,20,true).await.unwrap();
        db.settle_vault_custody(42,f,Outcome::Acknowledged,21,true).await.unwrap();
        let slots=[a.slot,b.slot];
        assert!(db.invalidate_vault_slots(42,Some("other"),&slots,22,true).await.is_err());
        assert!(db.invalidate_vault_slots(42,Some("alice"),&slots,22,false).await.is_err());
        assert!(db.invalidate_vault_slots(42,Some("alice"),&slots,15,true).await.is_err());
        assert!(db.vault_custody_records(42,true).await.unwrap().iter().all(|x|x.state==State::Parked));
        assert_eq!(db.invalidate_vault_slots(42,Some("alice"),&slots,22,true).await.unwrap(),2);
        let rows=db.vault_custody_records(42,true).await.unwrap();
        assert_eq!(rows.len(),2);
        assert!(rows.iter().all(|x|x.state==State::Uncertain&&x.revision==3));
        assert_eq!(db.invalidate_vault_slots(42,Some("alice"),&slots,23,true).await.unwrap(),0);
        let take=Intent{operation:Operation::Take,request:[9;32],issued_ms:24,deadline_ms:1024,..a};
        assert!(db.begin_vault_custody(42,take,3,24,true).await.is_err());
    }
    #[tokio::test]
    async fn schema_owner_and_sql_guards(){
        let d=tempfile::tempdir().unwrap();let db=fixture(&d,false).await;
        assert!(matches!(db.vault_custody_records(42,true).await,Err(Error::Unsupported)));
        assert!(matches!(db.vault_custody_records(43,true).await,Err(Error::Denied)));
        drop(db);
        let d=tempfile::tempdir().unwrap();let mut db=fixture(&d,true).await;
        let i=intent(Operation::Park,4,10);let f=db.begin_vault_custody(42,i,0,10,true).await.unwrap();
        db.settle_vault_custody(42,f,Outcome::Acknowledged,11,true).await.unwrap();
        assert_eq!(db.invalidate_vault_slot(42,[1;32],12,true).await.unwrap(),1);
        for sql in ["UPDATE connector_vault_custody SET state=2,revision=revision+1","DELETE FROM connector_vault_custody",
            "DELETE FROM connector_vault_intent_history","UPDATE connector_vault_intent_history SET operation=4"]{
            assert!(sqlx::query(sql).execute(&db.pool).await.is_err());
        }
    }
}
