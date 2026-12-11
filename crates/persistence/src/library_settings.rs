//! D19/D27/D28: owner-local library settings. Only an opaque host binding
//! is stored, never an arbitrary path, volume mount or authorization grant.
//! No default quota, relocation, directory creation, import or deletion.
use crate::{Instance,StoreError};
use sha2::{Digest,Sha256};
use sqlx::{Sqlite,Transaction};
pub type Hash=[u8;32];
const MAX_LIBRARIES:i64=64;
#[derive(Debug)]
pub enum Error{Invalid,Denied,Unsupported,Stale,Unreviewed,Store(StoreError)}
impl From<sqlx::Error> for Error{fn from(e:sqlx::Error)->Self{Self::Store(StoreError::Sql(e))}}
type Result<T>=std::result::Result<T,Error>;
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub struct Binding{pub library:Hash,pub volume:Hash,pub locator:Hash}
impl Binding{fn valid(self)->bool{self.library!=[0;32]&&self.volume!=[0;32]&&self.locator!=[0;32]}}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub struct Policy{pub max_store_bytes:u64,pub min_free_bytes:u64,pub inventory_limit:u32,pub enabled:bool}
impl Policy{
    fn valid(self)->bool{
        (1..=i64::MAX as u64).contains(&self.max_store_bytes)&&(1..=i64::MAX as u64).contains(&self.min_free_bytes)
        &&(1..=32768).contains(&self.inventory_limit)
    }
}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub struct Snapshot{pub binding:Binding,pub revision:u64,pub policy:Policy}
pub struct Review{uid:u32,owner:String,binding:Binding,prior:Option<Snapshot>,requested:Policy,hash:Hash}
impl Review{
    pub fn fingerprint(&self)->Hash{self.hash}
    pub fn previous(&self)->Option<Snapshot>{self.prior}
    pub fn requested(&self)->Policy{self.requested}
}
fn feed(h:&mut Sha256,p:Policy){
    h.update(p.max_store_bytes.to_le_bytes());h.update(p.min_free_bytes.to_le_bytes());
    h.update(p.inventory_limit.to_le_bytes());h.update([u8::from(p.enabled)]);
}
fn fingerprint(uid:u32,owner:&str,b:Binding,prior:Option<Snapshot>,p:Policy)->Hash{
    let mut h=Sha256::new();h.update(b"f17-library-settings-v1");h.update(uid.to_le_bytes());
    h.update((owner.len() as u64).to_le_bytes());h.update(owner.as_bytes());
    h.update(b.library);h.update(b.volume);h.update(b.locator);
    if let Some(s)=prior{h.update([1]);h.update(s.revision.to_le_bytes());feed(&mut h,s.policy);}else{h.update([0]);}
    feed(&mut h,p);h.finalize().into()
}
async fn owner(tx:&mut Transaction<'_,Sqlite>,uid:u32)->Result<String>{
    let id:Option<String>=sqlx::query_scalar("SELECT owner_id FROM local_owner WHERE linux_uid=?")
        .bind(i64::from(uid)).fetch_optional(&mut **tx).await?;
    let id=id.ok_or(Error::Denied)?;
    let n:i64=sqlx::query_scalar("SELECT count(*) FROM sqlite_schema WHERE (type='table' AND name='owner_model_library') OR (type='trigger' AND name IN ('owner_model_library_insert_guard','owner_model_library_update_guard','owner_model_library_delete_guard'))")
        .fetch_one(&mut **tx).await?;
    match n{4=>Ok(id),0=>Err(Error::Unsupported),_=>Err(Error::Invalid)}
}
fn hash(bytes:Vec<u8>)->Result<Hash>{bytes.try_into().map_err(|_|Error::Invalid)}
type Row=(Vec<u8>,Vec<u8>,Vec<u8>,i64,i64,i64,i64,i64);
fn decode(row:Row)->Result<Snapshot>{
    let(l,v,p,r,max,free,limit,enabled)=row;
    let binding=Binding{library:hash(l)?,volume:hash(v)?,locator:hash(p)?};
    if !binding.valid()||r<=0||max<=0||free<=0||!(1..=32768).contains(&limit)||!matches!(enabled,0|1){return Err(Error::Invalid);}
    Ok(Snapshot{binding,revision:r as u64,policy:Policy{max_store_bytes:max as u64,min_free_bytes:free as u64,
        inventory_limit:limit as u32,enabled:enabled==1}})
}
async fn read(tx:&mut Transaction<'_,Sqlite>,owner:&str,id:Hash)->Result<Option<Snapshot>>{
    let row:Option<Row>=sqlx::query_as("SELECT library_id,volume_id,locator_id,revision,max_store_bytes,min_free_bytes,inventory_limit,enabled FROM owner_model_library WHERE owner_id=? AND library_id=?")
        .bind(owner).bind(id.as_slice()).fetch_optional(&mut **tx).await?;
    row.map(decode).transpose()
}
async fn check_new(tx:&mut Transaction<'_,Sqlite>,owner:&str,b:Binding)->Result<()>{
    let n:i64=sqlx::query_scalar("SELECT count(*) FROM owner_model_library WHERE owner_id=?").bind(owner).fetch_one(&mut **tx).await?;
    if n>=MAX_LIBRARIES{return Err(Error::Invalid);}
    // Until shared reservations exist, one registered library per volume
    // and locator. Disabled rows retain the binding; no silent reassignment.
    let n:i64=sqlx::query_scalar("SELECT count(*) FROM owner_model_library WHERE owner_id=? AND (volume_id=? OR locator_id=?)")
        .bind(owner).bind(b.volume.as_slice()).bind(b.locator.as_slice()).fetch_one(&mut **tx).await?;
    if n!=0{return Err(Error::Denied);}Ok(())
}
impl Instance{
    pub async fn model_libraries(&self,uid:u32)->Result<Vec<Snapshot>>{
        let mut tx=self.pool.begin().await?;let owner=owner(&mut tx,uid).await?;
        let rows:Vec<Row>=sqlx::query_as("SELECT library_id,volume_id,locator_id,revision,max_store_bytes,min_free_bytes,inventory_limit,enabled FROM owner_model_library WHERE owner_id=? ORDER BY library_id LIMIT 65")
            .bind(&owner).fetch_all(&mut *tx).await?;
        if rows.len()>MAX_LIBRARIES as usize{return Err(Error::Invalid);}
        let result=rows.into_iter().map(decode).collect::<Result<Vec<_>>>()?;tx.commit().await?;Ok(result)
    }
    /// Read one exact owner-local binding. An asserted owner name is not
    /// authentication: the trusted caller must obtain UID/owner from its
    /// authenticated host context.
    pub async fn model_library_for_owner(&self,uid:u32,expected_owner:&str,id:Hash)->Result<Option<Snapshot>>{
        if id==[0;32]{return Err(Error::Invalid);}
        let mut tx=self.pool.begin().await?;
        let owner=owner(&mut tx,uid).await?;
        if owner!=expected_owner{return Err(Error::Denied);}
        let result=read(&mut tx,&owner,id).await?;
        tx.commit().await?;Ok(result)
    }
    /// Host must independently validate a private path and stable volume
    /// identity. No portable import, no path derivation from model input.
    pub async fn preview_model_library(&self,uid:u32,binding:Binding,expected:u64,requested:Policy,
        host_verified_binding:bool)->Result<Review>{
        if !host_verified_binding{return Err(Error::Denied);}
        if !binding.valid()||!requested.valid(){return Err(Error::Invalid);}
        let mut tx=self.pool.begin().await?;let owner=owner(&mut tx,uid).await?;
        let prior=read(&mut tx,&owner,binding.library).await?;
        if prior.map_or(0,|s|s.revision)!=expected{return Err(Error::Stale);}
        if let Some(s)=prior{if s.binding!=binding{return Err(Error::Denied);}}else{check_new(&mut tx,&owner,binding).await?;}
        let hash=fingerprint(uid,&owner,binding,prior,requested);tx.commit().await?;
        Ok(Review{uid,owner,binding,prior,requested,hash})
    }
    /// Metadata only. Host checks binding again before apply, and must
    /// drain affected jobs before replacing effective policy. Disabled
    /// never authorizes delete/relocation, and quotas never bypass OS checks.
    pub async fn apply_model_library(&mut self,uid:u32,review:Review,confirmed:Hash,host_verified_binding:bool)->Result<Snapshot>{
        if !host_verified_binding||uid!=review.uid{return Err(Error::Denied);}
        if confirmed!=review.hash{return Err(Error::Unreviewed);}
        let mut tx=self.pool.begin().await?;let owner=owner(&mut tx,uid).await?;
        if owner!=review.owner{return Err(Error::Denied);}
        let b=review.binding;let p=review.requested;
        let prior=read(&mut tx,&owner,b.library).await?;
        if prior!=review.prior||fingerprint(uid,&owner,b,prior,p)!=confirmed{return Err(Error::Stale);}
        let revision=prior.map_or(0,|s|s.revision).checked_add(1).filter(|r|*r<=i64::MAX as u64).ok_or(Error::Invalid)?;
        let n=if prior.is_none(){
            check_new(&mut tx,&owner,b).await?;
            sqlx::query("INSERT INTO owner_model_library(owner_id,library_id,volume_id,locator_id,revision,max_store_bytes,min_free_bytes,inventory_limit,enabled) VALUES(?,?,?,?,1,?,?,?,?)")
                .bind(&owner).bind(b.library.as_slice()).bind(b.volume.as_slice()).bind(b.locator.as_slice())
                .bind(p.max_store_bytes as i64).bind(p.min_free_bytes as i64).bind(i64::from(p.inventory_limit)).bind(i64::from(p.enabled))
                .execute(&mut *tx).await?.rows_affected()
        }else{
            sqlx::query("UPDATE owner_model_library SET revision=?,max_store_bytes=?,min_free_bytes=?,inventory_limit=?,enabled=? WHERE owner_id=? AND library_id=? AND revision=?")
                .bind(revision as i64).bind(p.max_store_bytes as i64).bind(p.min_free_bytes as i64).bind(i64::from(p.inventory_limit))
                .bind(i64::from(p.enabled)).bind(&owner).bind(b.library.as_slice()).bind((revision-1) as i64)
                .execute(&mut *tx).await?.rows_affected()
        };
        if n!=1{return Err(Error::Stale);}tx.commit().await?;Ok(Snapshot{binding:b,revision,policy:p})
    }
}
#[cfg(test)]
#[allow(clippy::unwrap_used,clippy::expect_used)]
mod tests{
    use super::*;
    use ai_domain::OwnerId;
    async fn fixture(d:&tempfile::TempDir,install:bool)->Instance{
        #[cfg(unix)]{use std::os::unix::fs::PermissionsExt;std::fs::set_permissions(d.path(),std::fs::Permissions::from_mode(0o700)).unwrap();}
        let mut db=Instance::initialize(d.path()).await.unwrap();db.bind_local_owner(42,&OwnerId::parse("alice").unwrap()).await.unwrap();
        if install{sqlx::raw_sql(include_str!("../../../docs/evidence/f17-library-settings/schema.sql")).execute(&db.pool).await.unwrap();}
        db
    }
    fn binding()->Binding{Binding{library:[1;32],volume:[2;32],locator:[3;32]}}
    fn policy()->Policy{Policy{max_store_bytes:1024*1024,min_free_bytes:1024,inventory_limit:100,enabled:true}}
    #[tokio::test]
    async fn schema_gate_owner_and_no_default(){
        let d=tempfile::tempdir().unwrap();let db=fixture(&d,false).await;
        assert!(matches!(db.model_libraries(42).await,Err(Error::Unsupported)));
        assert!(matches!(db.model_libraries(43).await,Err(Error::Denied)));
        assert!(db.preview_model_library(42,binding(),0,policy(),false).await.is_err());
    }
    #[tokio::test]
    async fn revision_disable_and_binding_immutability(){
        let d=tempfile::tempdir().unwrap();let mut db=fixture(&d,true).await;
        assert!(db.model_libraries(42).await.unwrap().is_empty());
        let a=db.preview_model_library(42,binding(),0,policy(),true).await.unwrap();
        let stale=db.preview_model_library(42,binding(),0,policy(),true).await.unwrap();let h=a.fingerprint();
        assert_eq!(db.apply_model_library(42,a,h,true).await.unwrap().revision,1);
        assert!(matches!(db.apply_model_library(42,stale,h,true).await,Err(Error::Stale)));
        let mut p=policy();p.enabled=false;
        let a=db.preview_model_library(42,binding(),1,p,true).await.unwrap();let h=a.fingerprint();
        assert_eq!(db.apply_model_library(42,a,h,true).await.unwrap().revision,2);
        assert_eq!(db.model_libraries(42).await.unwrap()[0].policy,p);
        let mut b=binding();b.volume=[9;32];assert!(db.preview_model_library(42,b,2,p,true).await.is_err());
        let mut b=binding();b.library=[9;32];b.locator=[8;32];assert!(db.preview_model_library(42,b,0,p,true).await.is_err());
    }
    #[tokio::test]
    async fn confirmation_and_database_guards(){
        let d=tempfile::tempdir().unwrap();let mut db=fixture(&d,true).await;
        let a=db.preview_model_library(42,binding(),0,policy(),true).await.unwrap();
        assert!(matches!(db.apply_model_library(42,a,[0;32],true).await,Err(Error::Unreviewed)));
        let a=db.preview_model_library(42,binding(),0,policy(),true).await.unwrap();let h=a.fingerprint();
        db.apply_model_library(42,a,h,true).await.unwrap();
        for sql in ["UPDATE owner_model_library SET revision=1","UPDATE owner_model_library SET revision=2,enabled=2",
            "UPDATE owner_model_library SET revision=2,volume_id=zeroblob(32)","DELETE FROM owner_model_library"]{
            assert!(sqlx::query(sql).execute(&db.pool).await.is_err());
        }
    }
}
