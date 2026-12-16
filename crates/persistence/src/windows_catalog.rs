//! Windows local catalog adapter. Canonical tables, transitions and scope
//! decoding remain shared; the only authority selector is the bound SID.
use crate::{Instance,Result,StoreError,WorkspaceRecord,ProjectRecord,SessionSummary,BrowserSessionScope};
use crate::{catalog::{page,valid_display_name},sessions::decode_scope,scheduled_jobs::{int,uint}};
use ai_domain::{ConversationId,ProjectId,SessionId,WorkspaceId};
use ai_provider_gateway::claude::manual::native::catalog::windows::{principal::Principal,verify_product_store};
use sqlx::{Sqlite,Transaction};

const SCOPE:&str="SELECT s.owner_id,s.conversation_id,p.workspace_id,p.project_id FROM conversation_session s
 JOIN local_windows_owner l ON l.owner_id=s.owner_id
 JOIN conversation c ON c.owner_id=s.owner_id AND c.conversation_id=s.conversation_id
 JOIN conversation_project b ON b.owner_id=c.owner_id AND b.conversation_id=c.conversation_id
 JOIN owner_project p ON p.owner_id=b.owner_id AND p.project_id=b.project_id
 JOIN owner_workspace w ON w.owner_id=p.owner_id AND w.workspace_id=p.workspace_id
 WHERE l.singleton=1 AND l.owner_id=?1 AND s.session_id=?2
 AND s.closed_ms IS NULL AND c.deleted_ms IS NULL AND p.retired=0 AND w.retired=0";
const CREATE_SESSION:&str="INSERT INTO conversation_session(owner_id,session_id,conversation_id,created_ms)
 SELECT c.owner_id,?2,c.conversation_id,max(?4,c.created_ms) FROM conversation c
 JOIN local_windows_owner o ON o.owner_id=c.owner_id
 WHERE o.singleton=1 AND o.owner_id=?1 AND c.conversation_id=?3 AND c.deleted_ms IS NULL
 ON CONFLICT(owner_id,session_id) DO NOTHING";

pub(super) struct Local<'a>{db:&'a Instance,principal:Principal}
impl<'a> Local<'a>{
    pub(super) async fn open(db:&'a Instance)->Result<Self>{
        let principal=Principal::current().map_err(|_|StoreError::OwnerBinding)?;
        let this=Self{db,principal};
        this.check()?;
        if db.windows_owner_id().await?.as_ref()!=Some(this.principal.owner()){return Err(StoreError::OwnerBinding);}
        this.check()?;
        Ok(this)
    }
    pub(super) fn check(&self)->Result<()>{
        verify_product_store(&self.principal,self.db.instance_directory()).map_err(|_|StoreError::UnsafePath)
    }
    pub(super) fn id(&self)->&str{self.principal.owner().as_str()}
    pub(super) async fn commit(&self,tx:Transaction<'_,Sqlite>)->Result<()>{
        self.check()?;
        tx.commit().await?;
        self.check()
    }
    async fn session(&self,tx:&mut Transaction<'_,Sqlite>,chat:&ConversationId,id:&SessionId,now:u64)->Result<BrowserSessionScope>{
        one(sqlx::query(CREATE_SESSION).bind(self.id()).bind(id.as_str()).bind(chat.as_str()).bind(int(now)?).execute(&mut **tx).await?.rows_affected())?;
        let row=sqlx::query_as(SCOPE).bind(self.id()).bind(id.as_str()).fetch_optional(&mut **tx).await?;
        let scope=decode_scope(id,row)?.ok_or(StoreError::SessionUnavailable)?;
        if scope.conversation!=*chat||&scope.owner!=self.principal.owner(){return Err(StoreError::Integrity);}
        Ok(scope)
    }
}
fn one(rows:u64)->Result<()>{if rows==1{Ok(())}else{Err(StoreError::CatalogUnavailable)}}
impl Instance{
    pub async fn windows_create_workspace(&self,id:&WorkspaceId)->Result<()>{
        let local=Local::open(self).await?;
        let mut tx=self.pool.begin().await?;
        one(sqlx::query("INSERT INTO owner_workspace(owner_id,workspace_id) SELECT owner_id,?2 FROM local_windows_owner WHERE singleton=1 AND owner_id=?1 AND NOT EXISTS(SELECT 1 FROM owner_workspace w WHERE w.owner_id=local_windows_owner.owner_id AND w.workspace_id=?2) ON CONFLICT(owner_id,workspace_id) DO NOTHING")
            .bind(local.id()).bind(id.as_str()).execute(&mut *tx).await?.rows_affected())?;
        local.commit(tx).await
    }
    pub async fn windows_create_project(&self,id:&ProjectId,workspace:&WorkspaceId)->Result<()>{
        let local=Local::open(self).await?;
        let mut tx=self.pool.begin().await?;
        one(sqlx::query("INSERT INTO owner_project(owner_id,project_id,workspace_id) SELECT w.owner_id,?2,w.workspace_id FROM owner_workspace w JOIN local_windows_owner l USING(owner_id) WHERE l.singleton=1 AND l.owner_id=?1 AND w.workspace_id=?3 AND w.retired=0 AND NOT EXISTS(SELECT 1 FROM owner_project p WHERE p.owner_id=w.owner_id AND p.project_id=?2) ON CONFLICT(owner_id,project_id) DO NOTHING")
            .bind(local.id()).bind(id.as_str()).bind(workspace.as_str()).execute(&mut *tx).await?.rows_affected())?;
        local.commit(tx).await
    }
    pub async fn windows_rename_project(&self,id:&ProjectId,name:&str)->Result<()>{
        if !valid_display_name(name){return Err(StoreError::InvalidProjectName);}
        let local=Local::open(self).await?;
        let mut tx=self.pool.begin().await?;
        one(sqlx::query("INSERT INTO owner_project_name(owner_id,project_id,display_name) SELECT p.owner_id,p.project_id,?3 FROM owner_project p JOIN local_windows_owner l USING(owner_id) JOIN owner_workspace w USING(owner_id,workspace_id) WHERE l.singleton=1 AND l.owner_id=?1 AND p.project_id=?2 AND p.retired=0 AND w.retired=0 ON CONFLICT(owner_id,project_id) DO UPDATE SET display_name=excluded.display_name")
            .bind(local.id()).bind(id.as_str()).bind(name).execute(&mut *tx).await?.rows_affected())?;
        local.commit(tx).await
    }
    /// New conversation, immutable project binding and first logical
    /// session are published together, or none is. No implicit projects.
    pub async fn windows_create_project_session(&self,project:&ProjectId,chat:&ConversationId,session:&SessionId,now:u64)->Result<BrowserSessionScope>{
        let local=Local::open(self).await?;
        let mut tx=self.pool.begin().await?;
        one(sqlx::query("INSERT INTO conversation(owner_id,conversation_id,created_ms) SELECT owner_id,?2,?3 FROM local_windows_owner WHERE singleton=1 AND owner_id=?1 ON CONFLICT(owner_id,conversation_id) DO NOTHING")
            .bind(local.id()).bind(chat.as_str()).bind(int(now)?).execute(&mut *tx).await?.rows_affected())?;
        one(sqlx::query("INSERT INTO conversation_project(owner_id,conversation_id,project_id) SELECT c.owner_id,c.conversation_id,p.project_id FROM conversation c JOIN local_windows_owner l USING(owner_id) JOIN owner_project p ON p.owner_id=c.owner_id JOIN owner_workspace w ON w.owner_id=p.owner_id AND w.workspace_id=p.workspace_id WHERE l.singleton=1 AND l.owner_id=?1 AND c.conversation_id=?2 AND p.project_id=?3 AND c.deleted_ms IS NULL AND p.retired=0 AND w.retired=0 AND NOT EXISTS(SELECT 1 FROM conversation_project b WHERE b.owner_id=c.owner_id AND b.conversation_id=c.conversation_id) AND NOT EXISTS(SELECT 1 FROM conversation_session s WHERE s.owner_id=c.owner_id AND s.conversation_id=c.conversation_id) ON CONFLICT(owner_id,conversation_id) DO NOTHING")
            .bind(local.id()).bind(chat.as_str()).bind(project.as_str()).execute(&mut *tx).await?.rows_affected())?;
        let scope=local.session(&mut tx,chat,session,now).await?;
        if scope.project!=*project{return Err(StoreError::Integrity);}
        local.commit(tx).await?;
        Ok(scope)
    }
    pub async fn windows_create_session(&self,chat:&ConversationId,session:&SessionId,now:u64)->Result<BrowserSessionScope>{
        let local=Local::open(self).await?;
        let mut tx=self.pool.begin().await?;
        let scope=local.session(&mut tx,chat,session,now).await?;
        local.commit(tx).await?;
        Ok(scope)
    }
    /// Logical close only; no native stop or release is inferred.
    pub async fn windows_close_session(&self,id:&SessionId,now:u64)->Result<()>{
        let local=Local::open(self).await?;
        let mut tx=self.pool.begin().await?;
        one(sqlx::query("UPDATE conversation_session SET closed_ms=max(?3,created_ms) WHERE owner_id=(SELECT owner_id FROM local_windows_owner WHERE singleton=1 AND owner_id=?1) AND session_id=?2 AND closed_ms IS NULL")
            .bind(local.id()).bind(id.as_str()).bind(int(now)?).execute(&mut *tx).await?.rows_affected())?;
        local.commit(tx).await
    }
    pub async fn windows_session_scope(&self,id:&SessionId)->Result<Option<BrowserSessionScope>>{
        let local=Local::open(self).await?;
        let row=sqlx::query_as(SCOPE).bind(local.id()).bind(id.as_str()).fetch_optional(&self.pool).await?;
        let scope=decode_scope(id,row)?;
        local.check()?;
        Ok(scope)
    }
    /// Exact live project parent; never infer a workspace from a folder.
    pub async fn windows_live_project(&self,id:&ProjectId)->Result<Option<WorkspaceId>>{
        let local=Local::open(self).await?;
        let row:Option<String>=sqlx::query_scalar("SELECT p.workspace_id FROM owner_project p JOIN local_windows_owner l USING(owner_id) JOIN owner_workspace w USING(owner_id,workspace_id) WHERE l.singleton=1 AND l.owner_id=?1 AND p.project_id=?2 AND p.retired=0 AND w.retired=0")
            .bind(local.id()).bind(id.as_str()).fetch_optional(&self.pool).await?;
        local.check()?;
        row.map(|id|WorkspaceId::parse(&id).map_err(|_|StoreError::Integrity)).transpose()
    }
    pub async fn windows_list_workspaces(&self,after:Option<&WorkspaceId>,limit:u32)->Result<Vec<WorkspaceRecord>>{
        let local=Local::open(self).await?;
        let rows:Vec<(String,bool)>=sqlx::query_as("SELECT w.workspace_id,w.retired FROM owner_workspace w JOIN local_windows_owner l USING(owner_id) WHERE l.singleton=1 AND l.owner_id=?1 AND w.workspace_id>?2 ORDER BY w.workspace_id LIMIT ?3")
            .bind(local.id()).bind(after.map_or("",WorkspaceId::as_str)).bind(page(limit)?).fetch_all(&self.pool).await?;
        local.check()?;
        rows.into_iter().map(|(id,retired)|Ok(WorkspaceRecord{id:WorkspaceId::parse(&id).map_err(|_|StoreError::Integrity)?,retired})).collect()
    }
    pub async fn windows_list_projects(&self,workspace:&WorkspaceId,after:Option<&ProjectId>,limit:u32)->Result<Vec<ProjectRecord>>{
        let local=Local::open(self).await?;
        let rows:Vec<(String,String,bool,String)>=sqlx::query_as("SELECT p.project_id,p.workspace_id,p.retired,COALESCE(n.display_name,p.project_id) FROM owner_project p JOIN local_windows_owner l USING(owner_id) LEFT JOIN owner_project_name n USING(owner_id,project_id) WHERE l.singleton=1 AND l.owner_id=?1 AND p.workspace_id=?2 AND p.project_id>?3 ORDER BY p.project_id LIMIT ?4")
            .bind(local.id()).bind(workspace.as_str()).bind(after.map_or("",ProjectId::as_str)).bind(page(limit)?).fetch_all(&self.pool).await?;
        local.check()?;
        rows.into_iter().map(|(id,workspace,retired,display_name)|{
            if !valid_display_name(&display_name){return Err(StoreError::Integrity);}
            Ok(ProjectRecord{id:ProjectId::parse(&id).map_err(|_|StoreError::Integrity)?,workspace:WorkspaceId::parse(&workspace).map_err(|_|StoreError::Integrity)?,retired,display_name})
        }).collect()
    }
    pub async fn windows_list_sessions(&self,after:Option<&SessionId>,limit:u32)->Result<Vec<SessionSummary>>{
        let local=Local::open(self).await?;
        if !(1..=16).contains(&limit){return Err(StoreError::InvalidSessionPage);}
        let rows:Vec<(String,String,i64,Option<i64>)>=sqlx::query_as("SELECT s.session_id,s.conversation_id,s.created_ms,s.closed_ms FROM conversation_session s JOIN local_windows_owner o ON o.owner_id=s.owner_id WHERE o.singleton=1 AND o.owner_id=?1 AND s.session_id>?2 ORDER BY s.session_id LIMIT ?3")
            .bind(local.id()).bind(after.map_or("",SessionId::as_str)).bind(i64::from(limit)).fetch_all(&self.pool).await?;
        local.check()?;
        rows.into_iter().map(|(id,chat,created,closed)|Ok(SessionSummary{id:SessionId::parse(&id).map_err(|_|StoreError::Integrity)?,conversation:ConversationId::parse(&chat).map_err(|_|StoreError::Integrity)?,created_ms:uint(created)?,closed_ms:closed.map(uint).transpose()?})).collect()
    }
}
