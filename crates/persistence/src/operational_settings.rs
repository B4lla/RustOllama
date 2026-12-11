//! Owner-local, nonportable safety preferences. No grant or automatic
//! service activation; no runtime schema installation. No invented limits
//! when unset: callers deny side effects until explicitly configured.
use crate::{Instance,StoreError};
use sha2::{Digest,Sha256};
use sqlx::{Sqlite,Transaction};
pub type Hash=[u8;32];
#[derive(Debug)]
pub enum Error{Denied,Unsupported,Invalid,Stale,Unreviewed,Store(StoreError)}
impl From<sqlx::Error> for Error{fn from(e:sqlx::Error)->Self{Self::Store(StoreError::Sql(e))}}
type Result<T>=std::result::Result<T,Error>;
pub const WRITE:u8=1;
pub const EXECUTE:u8=2;
pub const GIT:u8=4;
pub const NETWORK:u8=8;
pub const CREDENTIAL:u8=16;
pub const DELETE:u8=32;
pub const INSTALL:u8=64;
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub struct Settings{
    pub ask_mask:u8,pub terminal_ms:u64,pub terminal_bytes:u64,
    pub browser_redirects:u8,pub browser_wire:u64,pub browser_decoded:u64,
}
impl Settings{
    pub fn asks(self,bit:u8)->bool{self.ask_mask&bit==bit}
    fn valid(self)->bool{
        self.ask_mask<=127&&(1..=120_000).contains(&self.terminal_ms)
            &&(1..=1_048_576).contains(&self.terminal_bytes)&&self.browser_redirects<=10
            &&(1..=16_777_216).contains(&self.browser_wire)&&(1..=16_777_216).contains(&self.browser_decoded)
    }
}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub struct Snapshot{pub revision:u64,pub settings:Option<Settings>}
pub struct Review{uid:u32,owner:String,prior:Snapshot,requested:Settings,fingerprint:Hash}
impl Review{
    pub fn previous(&self)->Snapshot{self.prior}
    pub fn requested(&self)->Settings{self.requested}
    pub fn fingerprint(&self)->Hash{self.fingerprint}
}
fn feed(h:&mut Sha256,s:Settings){
    h.update([s.ask_mask,s.browser_redirects]);h.update(s.terminal_ms.to_le_bytes());h.update(s.terminal_bytes.to_le_bytes());
    h.update(s.browser_wire.to_le_bytes());h.update(s.browser_decoded.to_le_bytes());
}
fn fingerprint(uid:u32,owner:&str,prior:Snapshot,requested:Settings)->Hash{
    let mut h=Sha256::new();h.update(b"f17-operational-settings-v1");h.update(uid.to_le_bytes());
    h.update((owner.len() as u64).to_le_bytes());h.update(owner.as_bytes());h.update(prior.revision.to_le_bytes());
    if let Some(s)=prior.settings{h.update([1]);feed(&mut h,s);}else{h.update([0]);}
    feed(&mut h,requested);h.finalize().into()
}
async fn owner(tx:&mut Transaction<'_,Sqlite>,uid:u32)->Result<String>{
    let owner:Option<String>=sqlx::query_scalar("SELECT owner_id FROM local_owner WHERE linux_uid=?")
        .bind(i64::from(uid)).fetch_optional(&mut **tx).await?;
    let owner=owner.ok_or(Error::Denied)?;
    let n:i64=sqlx::query_scalar("SELECT count(*) FROM sqlite_schema WHERE (type='table' AND name='owner_operational_settings') OR (type='trigger' AND name IN ('owner_operational_settings_insert_guard','owner_operational_settings_update_guard','owner_operational_settings_delete_guard'))")
        .fetch_one(&mut **tx).await?;
    match n{4=>Ok(owner),0=>Err(Error::Unsupported),_=>Err(Error::Invalid)}
}
async fn read(tx:&mut Transaction<'_,Sqlite>,owner:&str)->Result<Snapshot>{
    type Row=(i64,i64,i64,i64,i64,i64,i64);
    let row:Option<Row>=sqlx::query_as("SELECT revision,ask_mask,terminal_ms,terminal_bytes,browser_redirects,browser_wire,browser_decoded FROM owner_operational_settings WHERE owner_id=?")
        .bind(owner).fetch_optional(&mut **tx).await?;
    let Some((revision,mask,ms,bytes,redirects,wire,decoded))=row else{return Ok(Snapshot{revision:0,settings:None});};
    let s=Settings{ask_mask:mask.try_into().map_err(|_|Error::Invalid)?,terminal_ms:ms.try_into().map_err(|_|Error::Invalid)?,
        terminal_bytes:bytes.try_into().map_err(|_|Error::Invalid)?,browser_redirects:redirects.try_into().map_err(|_|Error::Invalid)?,
        browser_wire:wire.try_into().map_err(|_|Error::Invalid)?,browser_decoded:decoded.try_into().map_err(|_|Error::Invalid)?};
    if revision<=0||!s.valid(){return Err(Error::Invalid);}
    Ok(Snapshot{revision:revision as u64,settings:Some(s)})
}
impl Instance{
    pub async fn operational_settings(&self,uid:u32)->Result<Snapshot>{
        let mut tx=self.pool.begin().await?;let id=owner(&mut tx,uid).await?;
        let result=read(&mut tx,&id).await?;tx.commit().await?;Ok(result)
    }
    /// Owner identity comes from the authenticated live host, not the
    /// requested preference or a model-controlled scope.
    pub async fn operational_settings_for_owner(&self,uid:u32,expected_owner:&str)->Result<Snapshot>{
        let mut tx=self.pool.begin().await?;let id=owner(&mut tx,uid).await?;
        if id!=expected_owner{return Err(Error::Denied);}
        let result=read(&mut tx,&id).await?;tx.commit().await?;Ok(result)
    }
    pub async fn preview_operational_settings(&self,uid:u32,expected:u64,requested:Settings)->Result<Review>{
        if !requested.valid(){return Err(Error::Invalid);}
        let mut tx=self.pool.begin().await?;let owner=owner(&mut tx,uid).await?;let prior=read(&mut tx,&owner).await?;
        if prior.revision!=expected{return Err(Error::Stale);}
        if expected>=i64::MAX as u64{return Err(Error::Invalid);}
        let fingerprint=fingerprint(uid,&owner,prior,requested);tx.commit().await?;
        Ok(Review{uid,owner,prior,requested,fingerprint})
    }
    pub async fn apply_operational_settings(&mut self,uid:u32,review:Review,confirmed:Hash,authorized:bool)->Result<Snapshot>{
        if !authorized||uid!=review.uid{return Err(Error::Denied);}
        if confirmed!=review.fingerprint{return Err(Error::Unreviewed);}
        let mut tx=self.pool.begin().await?;let id=owner(&mut tx,uid).await?;
        if id!=review.owner{return Err(Error::Denied);}
        let prior=read(&mut tx,&id).await?;
        if prior!=review.prior||fingerprint(uid,&id,prior,review.requested)!=confirmed{return Err(Error::Stale);}
        let revision=prior.revision.checked_add(1).filter(|r|*r<=i64::MAX as u64).ok_or(Error::Invalid)?;
        let p=review.requested;
        let n=if prior.revision==0{
            sqlx::query("INSERT INTO owner_operational_settings(owner_id,revision,ask_mask,terminal_ms,terminal_bytes,browser_redirects,browser_wire,browser_decoded) VALUES(?,1,?,?,?,?,?,?)")
                .bind(&id).bind(i64::from(p.ask_mask)).bind(p.terminal_ms as i64).bind(p.terminal_bytes as i64)
                .bind(i64::from(p.browser_redirects)).bind(p.browser_wire as i64).bind(p.browser_decoded as i64)
                .execute(&mut *tx).await?.rows_affected()
        }else{
            sqlx::query("UPDATE owner_operational_settings SET revision=?,ask_mask=?,terminal_ms=?,terminal_bytes=?,browser_redirects=?,browser_wire=?,browser_decoded=? WHERE owner_id=? AND revision=?")
                .bind(revision as i64).bind(i64::from(p.ask_mask)).bind(p.terminal_ms as i64).bind(p.terminal_bytes as i64)
                .bind(i64::from(p.browser_redirects)).bind(p.browser_wire as i64).bind(p.browser_decoded as i64)
                .bind(&id).bind(prior.revision as i64).execute(&mut *tx).await?.rows_affected()
        };
        if n!=1{return Err(Error::Stale);}
        tx.commit().await?;Ok(Snapshot{revision,settings:Some(p)})
    }
}
