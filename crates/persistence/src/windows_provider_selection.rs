//! Selection is persisted intent, never an authorization or provider thread.
use crate::{Instance,Result,StoreError,ProviderAccountKey,scheduled_jobs::{int,uint},cas_metadata::valid_id,windows_catalog::Local};
use ai_domain::SessionId;
use sqlx::SqliteConnection;

#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum SelectionState{Cleared,Selected,AccountRevoked,SessionUnavailable,ProviderBound,NotYetObserved}
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct ProviderSelection{
    pub session:SessionId,
    pub revision:u64,
    pub account:Option<ProviderAccountKey>,
    pub recorded_ms:u64,
    pub state:SelectionState,
}
const READ:&str="SELECT r.revision,r.account_id,r.account_epoch,r.recorded_ms,
 CASE WHEN NOT EXISTS(SELECT 1 FROM conversation_session s JOIN conversation c USING(owner_id,conversation_id)
 JOIN conversation_project b USING(owner_id,conversation_id)
 JOIN owner_project p USING(owner_id,project_id)
 JOIN owner_workspace w USING(owner_id,workspace_id)
 WHERE s.owner_id=r.owner_id AND s.session_id=r.session_id AND s.closed_ms IS NULL AND c.deleted_ms IS NULL AND p.retired=0 AND w.retired=0) THEN 'closed'
 WHEN r.recorded_ms>?3 THEN 'future'
 WHEN EXISTS(SELECT 1 FROM provider_session_binding b WHERE b.owner_id=r.owner_id AND b.session_id=r.session_id) THEN 'bound'
 WHEN r.account_id IS NULL THEN 'cleared'
 WHEN NOT EXISTS(SELECT 1 FROM provider_account_epoch a WHERE a.owner_id=r.owner_id AND a.account_id=r.account_id AND a.epoch=r.account_epoch AND a.provider='claude' AND a.billing_kind='subscription' AND a.revoked_ms IS NULL AND a.bound_ms<=?3 AND a.epoch=(SELECT max(epoch) FROM provider_account_epoch WHERE owner_id=a.owner_id AND account_id=a.account_id)) THEN 'revoked'
 ELSE 'selected' END
 FROM provider_selection_revision r JOIN local_windows_owner w USING(owner_id)
 WHERE w.singleton=1 AND w.owner_id=?1 AND r.session_id=?2 ORDER BY r.revision DESC LIMIT 1";
async fn read(conn:&mut SqliteConnection,owner:&str,session:&SessionId,now:u64)->Result<Option<ProviderSelection>>{
    let row:Option<(i64,Option<String>,Option<i64>,i64,String)>=sqlx::query_as(READ).bind(owner).bind(session.as_str()).bind(int(now)?).fetch_optional(conn).await?;
    row.map(|(revision,id,epoch,recorded,state)|{
        if revision<=0{return Err(StoreError::Integrity);}
        let account=match(id,epoch){
            (Some(id),Some(epoch)) if valid_id(&id)&&epoch>0=>Some(ProviderAccountKey{id,epoch:uint(epoch)?}),
            (None,None)=>None,_=>return Err(StoreError::Integrity),
        };
        let state=match state.as_str(){
            "closed"=>SelectionState::SessionUnavailable,"future"=>SelectionState::NotYetObserved,
            "bound"=>SelectionState::ProviderBound,"cleared"=>SelectionState::Cleared,
            "revoked"=>SelectionState::AccountRevoked,"selected"=>SelectionState::Selected,
            _=>return Err(StoreError::Integrity),
        };
        Ok(ProviderSelection{session:session.clone(),revision:uint(revision)?,account,recorded_ms:uint(recorded)?,state})
    }).transpose()
}
impl Instance{
    pub async fn windows_provider_selection(&self,session:&SessionId,now:u64)->Result<Option<ProviderSelection>>{
        let local=Local::open(self).await?;
        let mut conn=self.pool.acquire().await?;
        let result=read(&mut conn,local.id(),session,now).await?;
        local.check()?;
        Ok(result)
    }
    /// Exact compare-and-swap revision. No implicit rotation/retry. The
    /// trusted host must independently verify provider identity before select.
    pub async fn windows_set_provider_selection(&self,session:&SessionId,expected:u64,account:Option<&ProviderAccountKey>,now:u64)->Result<ProviderSelection>{
        if account.is_some_and(|k|!valid_id(&k.id)||k.epoch==0){return Err(StoreError::ProviderTransition);}
        let local=Local::open(self).await?;
        let mut tx=self.pool.begin().await?;
        let previous=read(&mut tx,local.id(),session,now).await?;
        if previous.as_ref().map_or(0,|p|p.revision)!=expected||
            previous.as_ref().is_some_and(|p|p.recorded_ms>now||p.account.as_ref()==account)||
            (previous.is_none()&&account.is_none()){
            return Err(StoreError::ProviderTransition);
        }
        let next=expected.checked_add(1).ok_or(StoreError::IntegerRange)?;
        sqlx::query("INSERT INTO provider_selection_revision(owner_id,session_id,revision,account_id,account_epoch,recorded_ms) VALUES(?,?,?,?,?,?)")
            .bind(local.id()).bind(session.as_str()).bind(int(next)?).bind(account.map(|k|k.id.as_str())).bind(account.map(|k|int(k.epoch)).transpose()?).bind(int(now)?).execute(&mut *tx).await?;
        let result=read(&mut tx,local.id(),session,now).await?.ok_or(StoreError::Integrity)?;
        if result.revision!=next||result.account.as_ref()!=account||result.state!=if account.is_some(){SelectionState::Selected}else{SelectionState::Cleared}{return Err(StoreError::Integrity);}
        local.commit(tx).await?;
        Ok(result)
    }
}

#[derive(Debug,Clone,PartialEq,Eq)]
pub struct ProviderSelectionPage{
    pub records:Vec<ProviderSelection>,
    pub next:Option<SessionId>,
}
impl Instance{
    /// Latest selection revision per session, including cleared and
    /// historical states. One read transaction pins the page.
    pub async fn windows_provider_selections(&self,after:Option<&SessionId>,limit:u32,now:u64)->Result<ProviderSelectionPage>{
        if !(1..=16).contains(&limit){return Err(StoreError::InvalidCatalogPage);}
        let local=Local::open(self).await?;
        let mut tx=self.pool.begin().await?;
        let ids:Vec<String>=sqlx::query_scalar("SELECT DISTINCT session_id FROM provider_selection_revision WHERE owner_id=?1 AND session_id>?2 ORDER BY session_id LIMIT ?3")
            .bind(local.id()).bind(after.map_or("",SessionId::as_str)).bind(i64::from(limit)+1).fetch_all(&mut *tx).await?;
        let more=ids.len()>limit as usize;
        let mut records=Vec::new();
        for id in ids.into_iter().take(limit as usize){
            let id=SessionId::parse(&id).map_err(|_|StoreError::Integrity)?;
            records.push(read(&mut tx,local.id(),&id,now).await?.ok_or(StoreError::Integrity)?);
        }
        let next=if more{Some(records.last().ok_or(StoreError::Integrity)?.session.clone())}else{None};
        local.commit(tx).await?;
        Ok(ProviderSelectionPage{records,next})
    }
}
