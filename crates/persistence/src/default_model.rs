//! Nonportable requested model preference. Not installed-model authority,
//! a runtime grant or reference lease. Schema is staged, never auto-installed.
use crate::{Instance,PreferenceScope,StoreError};
use sha2::{Digest,Sha256};
use sqlx::{Sqlite,Transaction};
pub type Hash=[u8;32];
#[derive(Debug)]
pub enum Error{Denied,Unsupported,Invalid,Stale,Unreviewed,Store(StoreError)}
impl From<sqlx::Error> for Error{fn from(e:sqlx::Error)->Self{Self::Store(StoreError::Sql(e))}}
type Result<T>=std::result::Result<T,Error>;
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub struct Selection{pub library:Hash,pub manifest:Hash}
impl Selection{fn valid(self)->bool{self.library!=[0;32]&&self.manifest!=[0;32]}}
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct Resolved{pub selection:Selection,pub source:PreferenceScope,pub revision:u64,pub library_revision:Option<u64>,pub library_enabled:bool}
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct Snapshot{pub direct_revision:u64,pub direct:Option<Selection>,pub effective:Option<Resolved>}
pub struct Review{uid:u32,owner:String,scope:PreferenceScope,prior:Snapshot,requested:Option<Selection>,
    projected:Option<Resolved>,fingerprint:Hash}
impl Review{
    pub fn previous(&self)->&Snapshot{&self.prior}
    pub fn requested(&self)->Option<Selection>{self.requested}
    pub fn projected(&self)->Option<&Resolved>{self.projected.as_ref()}
    pub fn fingerprint(&self)->Hash{self.fingerprint}
}
fn decode(l:Option<Vec<u8>>,m:Option<Vec<u8>>)->Result<Option<Selection>>{
    match(l,m){
        (None,None)=>Ok(None),
        (Some(l),Some(m))=>{
            let s=Selection{library:l.try_into().map_err(|_|Error::Invalid)?,manifest:m.try_into().map_err(|_|Error::Invalid)?};
            if !s.valid(){return Err(Error::Invalid);}Ok(Some(s))
        },
        _=>Err(Error::Invalid),
    }
}
async fn owner(tx:&mut Transaction<'_,Sqlite>,uid:u32,scope:&PreferenceScope)->Result<String>{
    let(k,id)=scope.parts();
    let owner:Option<String>=sqlx::query_scalar("SELECT s.owner_id FROM owner_preference_scope s JOIN local_owner l USING(owner_id) WHERE l.linux_uid=? AND s.kind=? AND s.id=? AND s.live=1")
        .bind(i64::from(uid)).bind(k).bind(id).fetch_optional(&mut **tx).await?;
    let owner=owner.ok_or(Error::Denied)?;
    let n:i64=sqlx::query_scalar("SELECT count(*) FROM sqlite_schema WHERE (type='table' AND name IN ('owner_default_model','owner_model_library')) OR (type='trigger' AND name IN ('owner_default_model_insert_guard','owner_default_model_update_guard','owner_default_model_delete_guard','owner_model_library_insert_guard','owner_model_library_update_guard','owner_model_library_delete_guard'))")
        .fetch_one(&mut **tx).await?;
    if n!=8{return Err(Error::Unsupported);}Ok(owner)
}
async fn library(tx:&mut Transaction<'_,Sqlite>,owner:&str,s:Selection)->Result<(Option<u64>,bool)>{
    let row:Option<(i64,i64)>=sqlx::query_as("SELECT revision,enabled FROM owner_model_library WHERE owner_id=? AND library_id=?")
        .bind(owner).bind(s.library.as_slice()).fetch_optional(&mut **tx).await?;
    match row{None=>Ok((None,false)),Some((r,e)) if r>0&&matches!(e,0|1)=>Ok((Some(r as u64),e==1)),_=>Err(Error::Invalid)}
}
async fn resolved(tx:&mut Transaction<'_,Sqlite>,uid:u32,scope:&PreferenceScope,owner:&str,skip:bool)->Result<Option<Resolved>>{
    let(k,id)=scope.parts();
    type Row=(i64,String,i64,Option<Vec<u8>>,Option<Vec<u8>>);
    let row:Option<Row>=sqlx::query_as("SELECT p.scope_kind,p.scope_id,p.revision,p.library_id,p.manifest_id FROM owner_preference_scope s JOIN local_owner l USING(owner_id) JOIN owner_default_model p ON p.owner_id=s.owner_id AND p.library_id IS NOT NULL AND ((p.scope_kind=0 AND p.scope_id='global') OR (p.scope_kind=1 AND p.scope_id=s.workspace_id) OR (p.scope_kind=2 AND p.scope_id=s.project_id) OR (p.scope_kind=3 AND s.kind=3 AND p.scope_id=s.id)) WHERE l.linux_uid=?1 AND s.kind=?2 AND s.id=?3 AND s.live=1 AND (?4=0 OR NOT(p.scope_kind=?2 AND p.scope_id=?3)) ORDER BY p.scope_kind DESC LIMIT 1")
        .bind(i64::from(uid)).bind(k).bind(id).bind(i64::from(skip)).fetch_optional(&mut **tx).await?;
    let Some((kind,id,r,l,m))=row else{return Ok(None);};
    let selection=decode(l,m)?.ok_or(Error::Invalid)?;
    if r<=0{return Err(Error::Invalid);}
    let source=PreferenceScope::parse(kind,&id).map_err(Error::Store)?;
    let(library_revision,library_enabled)=library(tx,owner,selection).await?;
    Ok(Some(Resolved{selection,source,revision:r as u64,library_revision,library_enabled}))
}
async fn read(tx:&mut Transaction<'_,Sqlite>,uid:u32,scope:&PreferenceScope,owner:&str)->Result<Snapshot>{
    let(k,id)=scope.parts();
    let row:Option<(i64,Option<Vec<u8>>,Option<Vec<u8>>)>=sqlx::query_as("SELECT revision,library_id,manifest_id FROM owner_default_model WHERE owner_id=? AND scope_kind=? AND scope_id=?")
        .bind(owner).bind(k).bind(id).fetch_optional(&mut **tx).await?;
    let(direct_revision,direct)=match row{None=>(0,None),Some((r,l,m)) if r>0=>(r as u64,decode(l,m)?),_=>return Err(Error::Invalid)};
    Ok(Snapshot{direct_revision,direct,effective:resolved(tx,uid,scope,owner,false).await?})
}
fn field(h:&mut Sha256,b:&[u8]){h.update((b.len() as u64).to_le_bytes());h.update(b);}
fn selection(h:&mut Sha256,s:Option<Selection>){match s{Some(s)=>{h.update([1]);h.update(s.library);h.update(s.manifest);},None=>h.update([0])}}
fn feed_resolved(h:&mut Sha256,r:Option<&Resolved>){
    selection(h,r.map(|s|s.selection));
    if let Some(s)=r{let(k,id)=s.source.parts();h.update(k.to_le_bytes());field(h,id.as_bytes());h.update(s.revision.to_le_bytes());
        h.update(s.library_revision.unwrap_or(0).to_le_bytes());h.update([u8::from(s.library_enabled)]);}
}
fn fingerprint(uid:u32,owner:&str,scope:&PreferenceScope,prior:&Snapshot,requested:Option<Selection>,projected:Option<&Resolved>)->Hash{
    let mut h=Sha256::new();h.update(b"f17-default-model-v1");h.update(uid.to_le_bytes());field(&mut h,owner.as_bytes());
    let(k,id)=scope.parts();h.update(k.to_le_bytes());field(&mut h,id.as_bytes());
    h.update(prior.direct_revision.to_le_bytes());selection(&mut h,prior.direct);feed_resolved(&mut h,prior.effective.as_ref());
    selection(&mut h,requested);feed_resolved(&mut h,projected);h.finalize().into()
}
async fn preview(tx:&mut Transaction<'_,Sqlite>,uid:u32,scope:&PreferenceScope,expected:u64,requested:Option<Selection>)->Result<Review>{
    let owner=owner(tx,uid,scope).await?;let prior=read(tx,uid,scope,&owner).await?;
    if expected!=prior.direct_revision{return Err(Error::Stale);}
    let revision=expected.checked_add(1).filter(|r|*r<=i64::MAX as u64).ok_or(Error::Invalid)?;
    let projected=if let Some(s)=requested{
        if !s.valid(){return Err(Error::Invalid);}
        let(library_revision,library_enabled)=library(tx,&owner,s).await?;
        if !library_enabled||library_revision.is_none(){return Err(Error::Denied);}
        Some(Resolved{selection:s,source:scope.clone(),revision,library_revision,library_enabled})
    }else{resolved(tx,uid,scope,&owner,true).await?};
    let fingerprint=fingerprint(uid,&owner,scope,&prior,requested,projected.as_ref());
    Ok(Review{uid,owner,scope:scope.clone(),prior,requested,projected,fingerprint})
}
impl Instance{
    pub async fn default_model(&self,uid:u32,scope:&PreferenceScope)->Result<Snapshot>{
        let mut tx=self.pool.begin().await?;let owner=owner(&mut tx,uid,scope).await?;
        let s=read(&mut tx,uid,scope,&owner).await?;tx.commit().await?;Ok(s)
    }
    pub async fn preview_default_model(&self,uid:u32,scope:&PreferenceScope,expected:u64,requested:Option<Selection>)->Result<Review>{
        let mut tx=self.pool.begin().await?;let r=preview(&mut tx,uid,scope,expected,requested).await?;
        tx.commit().await?;Ok(r)
    }
    /// Preference only; runtime must verify authoritative installed inventory,
    /// binding, checksum and admission before dispatch.
    pub async fn apply_default_model(&mut self,uid:u32,review:Review,confirmed:Hash,authorized:bool)->Result<Snapshot>{
        if !authorized||uid!=review.uid{return Err(Error::Denied);}
        if confirmed!=review.fingerprint{return Err(Error::Unreviewed);}
        let mut tx=self.pool.begin().await?;
        let live=preview(&mut tx,uid,&review.scope,review.prior.direct_revision,review.requested).await?;
        if live.fingerprint!=confirmed||live.owner!=review.owner{return Err(Error::Stale);}
        let(k,id)=review.scope.parts();let revision=review.prior.direct_revision+1;
        let l=review.requested.as_ref().map(|s|s.library.as_slice());
        let m=review.requested.as_ref().map(|s|s.manifest.as_slice());
        let n=if revision==1{
            sqlx::query("INSERT INTO owner_default_model(owner_id,scope_kind,scope_id,revision,library_id,manifest_id) VALUES(?,?,?,1,?,?)")
                .bind(&review.owner).bind(k).bind(id).bind(l).bind(m).execute(&mut *tx).await?.rows_affected()
        }else{
            sqlx::query("UPDATE owner_default_model SET revision=?,library_id=?,manifest_id=? WHERE owner_id=? AND scope_kind=? AND scope_id=? AND revision=?")
                .bind(revision as i64).bind(l).bind(m).bind(&review.owner).bind(k).bind(id).bind((revision-1) as i64)
                .execute(&mut *tx).await?.rows_affected()
        };
        if n!=1{return Err(Error::Stale);}
        let result=read(&mut tx,uid,&review.scope,&review.owner).await?;
        if result.effective!=review.projected{return Err(Error::Stale);}
        tx.commit().await?;Ok(result)
    }
}
