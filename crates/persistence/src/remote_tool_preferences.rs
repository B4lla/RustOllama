//! Atomic tool exposure preferences on the existing F01 extension schema.
//! These are inert settings, never credential or execution authority.
use crate::{Instance,StoreError};
use ai_domain::{SessionId,ConversationId,WorkspaceId,ProjectId};
use sqlx::{Sqlite,Transaction};

type Hash=[u8;32];
#[derive(Debug)]
pub enum Error{Unsupported,Denied,Invalid,Stale,Store(StoreError)}
impl From<sqlx::Error> for Error{fn from(e:sqlx::Error)->Self{Self::Store(StoreError::Sql(e))}}
type Result<T>=std::result::Result<T,Error>;
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum Mode{Off,OnDemand,AlwaysExposed}
impl Mode{
    fn parse(s:&str)->Result<Self>{match s{"off"=>Ok(Self::Off),"on_demand"=>Ok(Self::OnDemand),"always_exposed"=>Ok(Self::AlwaysExposed),_=>Err(Error::Invalid)}}
    fn text(self)->&'static str{match self{Self::Off=>"off",Self::OnDemand=>"on_demand",Self::AlwaysExposed=>"always_exposed"}}
}
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct SessionScope{
    pub session:SessionId,pub conversation:ConversationId,pub workspace:WorkspaceId,pub project:Option<ProjectId>,
}
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct Catalog{
    pub installation:String,pub account:String,pub epoch:u64,pub digest:Hash,pub manifest:Hash,
}
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct Tool{
    pub id:String,pub schema:Hash,pub action:String,pub version:u64,pub mode:Mode,
}
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct Snapshot{
    pub catalog_no:u64,pub expires_ms:u64,pub tools:Vec<Tool>,
}
fn int(n:u64)->Result<i64>{i64::try_from(n).map_err(|_|Error::Invalid)}
fn uint(n:i64)->Result<u64>{u64::try_from(n).map_err(|_|Error::Invalid)}
fn valid_id(s:&str)->bool{!s.is_empty()&&s.len()<=128&&s.bytes().all(|b|b.is_ascii_alphanumeric()||matches!(b,b'_'|b'-'))}
fn hash(v:Vec<u8>)->Result<Hash>{let h:Hash=v.try_into().map_err(|_|Error::Invalid)?;if h==[0;32]{return Err(Error::Invalid);}Ok(h)}
async fn require(tx:&mut Transaction<'_,Sqlite>,uid:u32,owner:&str,s:&SessionScope)->Result<()>{
    let n:i64=sqlx::query_scalar("SELECT count(*) FROM sqlite_schema WHERE type='table' AND name IN ('extension_installation','extension_revision','extension_activation','connector_account','connector_catalog_revision','connector_catalog_seal','connector_tool','tool_exposure_revision')")
        .fetch_one(&mut **tx).await?;
    if n!=8{return Err(Error::Unsupported);}
    require_session(tx,uid,owner,s).await
}
/// Shared session identity check; independent of extension catalog tables.
/// Does not create grants or authenticate a caller-provided UID.
async fn require_session(tx:&mut Transaction<'_,Sqlite>,uid:u32,owner:&str,s:&SessionScope)->Result<()>{
    let n:i64=sqlx::query_scalar("SELECT count(*) FROM local_owner l JOIN owner_preference_scope p USING(owner_id) JOIN conversation_session s ON s.owner_id=l.owner_id AND s.session_id=p.id JOIN conversation c ON c.owner_id=s.owner_id AND c.conversation_id=s.conversation_id WHERE l.linux_uid=? AND l.owner_id=? AND p.kind=3 AND p.id=? AND p.live=1 AND p.workspace_id=? AND p.project_id IS ? AND s.conversation_id=? AND s.closed_ms IS NULL AND c.deleted_ms IS NULL")
        .bind(i64::from(uid)).bind(owner).bind(s.session.as_str()).bind(s.workspace.as_str())
        .bind(s.project.as_ref().map(ProjectId::as_str)).bind(s.conversation.as_str()).fetch_one(&mut **tx).await?;
    if n!=1{return Err(Error::Denied);}Ok(())
}
/// Non-secret identity of an account attached to the latest activation.
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct AccountObservation{
    pub installation_revision:u64,pub activation:u64,pub epoch:u64,
    pub bound_ms:u64,pub environment:String,
}
async fn live_account(tx:&mut Transaction<'_,Sqlite>,owner:&str,s:&SessionScope,
    installation:&str,account:&str,epoch:u64,manifest:Hash,now:u64)->Result<AccountObservation>{
    if !valid_id(installation)||!valid_id(account)||epoch==0||manifest==[0;32]||now==0{return Err(Error::Invalid);}
    let row:Option<(i64,i64,i64,i64,String)>=sqlx::query_as(
        "SELECT r.revision_no,x.version_no,a.epoch,a.bound_ms,a.environment
         FROM extension_installation i
         JOIN extension_activation x USING(owner_id,installation_id)
         JOIN extension_revision r ON r.owner_id=x.owner_id AND r.installation_id=x.installation_id AND r.revision_no=x.revision_no
         JOIN connector_account a USING(owner_id,installation_id)
         JOIN owner_preference_scope source ON source.owner_id=i.owner_id AND source.kind=i.scope_kind AND source.id=i.scope_id
         WHERE i.owner_id=?1 AND i.installation_id=?2 AND a.account_id=?3 AND a.epoch=?4
         AND r.manifest_hash=?5 AND i.retired_ms IS NULL AND i.kind IN ('connector','mcp')
         AND a.revoked_ms IS NULL AND a.bound_ms<=?6 AND x.recorded_ms<=a.bound_ms AND r.reviewed_ms<=x.recorded_ms
         AND x.version_no=(SELECT max(z.version_no) FROM extension_activation z WHERE z.owner_id=i.owner_id AND z.installation_id=i.installation_id)
         AND a.epoch=(SELECT max(z.epoch) FROM connector_account z WHERE z.owner_id=a.owner_id AND z.installation_id=a.installation_id AND z.account_id=a.account_id)
         AND source.live=1 AND (i.scope_kind=0 OR (i.scope_kind=1 AND i.scope_id=?7) OR (i.scope_kind=2 AND i.scope_id=?8))")
        .bind(owner).bind(installation).bind(account).bind(int(epoch)?).bind(manifest.as_slice()).bind(int(now)?)
        .bind(s.workspace.as_str()).bind(s.project.as_ref().map(ProjectId::as_str)).fetch_optional(&mut **tx).await?;
    let (revision,activation,actual,bound,environment)=row.ok_or(Error::Stale)?;
    if revision<=0||activation<=0||uint(actual)?!=epoch||!matches!(environment.as_str(),"development"|"test"|"production"){
        return Err(Error::Stale);
    }
    Ok(AccountObservation{installation_revision:uint(revision)?,activation:uint(activation)?,epoch,bound_ms:uint(bound)?,environment})
}
async fn load(tx:&mut Transaction<'_,Sqlite>,owner:&str,s:&SessionScope,c:&Catalog,now:u64)->Result<Snapshot>{
    if !valid_id(&c.installation)||!valid_id(&c.account)||c.epoch==0||c.digest==[0;32]||c.manifest==[0;32]||now==0{return Err(Error::Invalid);}
    live_account(tx,owner,s,&c.installation,&c.account,c.epoch,c.manifest,now).await?;
    let at=int(now)?;let epoch=int(c.epoch)?;
    let row:Option<(i64,i64)>=sqlx::query_as("SELECT c.catalog_no,c.expires_ms FROM connector_catalog_revision c JOIN connector_catalog_seal z USING(owner_id,installation_id,account_id,epoch,catalog_no) JOIN connector_account a USING(owner_id,installation_id,account_id,epoch) JOIN extension_current_revision x USING(owner_id,installation_id) JOIN extension_installation i USING(owner_id,installation_id) JOIN extension_revision r ON r.owner_id=x.owner_id AND r.installation_id=x.installation_id AND r.revision_no=x.revision_no JOIN owner_preference_scope source ON source.owner_id=i.owner_id AND source.kind=i.scope_kind AND source.id=i.scope_id WHERE c.owner_id=?1 AND c.installation_id=?2 AND c.account_id=?3 AND c.epoch=?4 AND c.catalog_hash=?5 AND r.manifest_hash=?6 AND a.revoked_ms IS NULL AND a.bound_ms<=?7 AND z.sealed_ms<=?7 AND c.expires_ms>?7 AND c.installation_revision=x.revision_no AND source.live=1 AND (i.scope_kind=0 OR (i.scope_kind=1 AND i.scope_id=?8) OR (i.scope_kind=2 AND i.scope_id=?9)) AND c.catalog_no=(SELECT max(p.catalog_no) FROM connector_catalog_revision p WHERE p.owner_id=c.owner_id AND p.installation_id=c.installation_id AND p.account_id=c.account_id AND p.epoch=c.epoch)")
        .bind(owner).bind(&c.installation).bind(&c.account).bind(epoch).bind(c.digest.as_slice()).bind(c.manifest.as_slice()).bind(at)
        .bind(s.workspace.as_str()).bind(s.project.as_ref().map(ProjectId::as_str)).fetch_optional(&mut **tx).await?;
    let (catalog,expiry)=row.ok_or(Error::Stale)?;
    let rows:Vec<(String,Vec<u8>,String,Option<i64>,Option<String>,Option<i64>)>=sqlx::query_as("SELECT t.tool_id,t.schema_hash,t.action,e.version_no,e.mode,e.recorded_ms FROM connector_tool t LEFT JOIN tool_exposure_revision e ON e.owner_id=t.owner_id AND e.scope_kind=3 AND e.scope_id=?1 AND e.installation_id=t.installation_id AND e.account_id=t.account_id AND e.epoch=t.epoch AND e.catalog_no=t.catalog_no AND e.tool_id=t.tool_id AND e.version_no=(SELECT max(p.version_no) FROM tool_exposure_revision p WHERE p.owner_id=e.owner_id AND p.scope_kind=e.scope_kind AND p.scope_id=e.scope_id AND p.installation_id=e.installation_id AND p.account_id=e.account_id AND p.epoch=e.epoch AND p.catalog_no=e.catalog_no AND p.tool_id=e.tool_id) WHERE t.owner_id=?2 AND t.installation_id=?3 AND t.account_id=?4 AND t.epoch=?5 AND t.catalog_no=?6 ORDER BY t.tool_id LIMIT 257")
        .bind(s.session.as_str()).bind(owner).bind(&c.installation).bind(&c.account).bind(epoch).bind(catalog).fetch_all(&mut **tx).await?;
    if rows.len()>256{return Err(Error::Invalid);}
    let mut tools=Vec::with_capacity(rows.len());
    for (id,schema,action,version,mode,recorded) in rows{
        if !valid_id(&id)||!matches!(action.as_str(),"read"|"write"|"execute"|"network"|"credential"|"delete"|"git_mutation"|"install"){return Err(Error::Invalid);}
        let (version,mode)=match(version,mode,recorded){
            (None,None,None)=>(0,Mode::Off),
            (Some(v),Some(m),Some(t)) if v>0&&t<=at=>(uint(v)?,Mode::parse(&m)?),
            _=>return Err(Error::Stale),
        };
        tools.push(Tool{id,schema:hash(schema)?,action,version,mode});
    }
    Ok(Snapshot{catalog_no:uint(catalog)?,expires_ms:uint(expiry)?,tools})
}
impl Instance{
    /// Append the reviewed, inactive discovery to the authoritative
    /// catalog. The exact active installation and account epoch must
    /// already exist; no credentials or account registration here.
    pub async fn seal_remote_tool_catalog(&mut self,uid:u32,owner:&str,scope:&SessionScope,catalog:&Catalog,
        expected:u64,expires_ms:u64,tools:&[Tool],now:u64)->Result<Snapshot>{
        if !valid_id(&catalog.installation)||!valid_id(&catalog.account)||catalog.epoch==0
            ||catalog.digest==[0;32]||catalog.manifest==[0;32]||now==0||expires_ms<=now
            ||expires_ms-now>300_000||tools.len()>256
            ||tools.iter().any(|t|!valid_id(&t.id)||t.schema==[0;32]||t.version!=0||t.mode!=Mode::Off
                ||!matches!(t.action.as_str(),"read"|"write"|"execute"|"network"|"credential"|"delete"|"git_mutation"|"install"))
            ||tools.windows(2).any(|p|p[0].id>=p[1].id){return Err(Error::Invalid);}
        let mut tx=self.pool.begin().await?;
        require(&mut tx,uid,owner,scope).await?;
        let live=live_account(&mut tx,owner,scope,&catalog.installation,&catalog.account,catalog.epoch,catalog.manifest,now).await?;
        let epoch=int(catalog.epoch)?;let at=int(now)?;
        let inst:Option<i64>=sqlx::query_scalar("SELECT x.revision_no FROM extension_current_revision x JOIN extension_installation i USING(owner_id,installation_id) JOIN extension_revision r ON r.owner_id=x.owner_id AND r.installation_id=x.installation_id AND r.revision_no=x.revision_no JOIN connector_account a USING(owner_id,installation_id) JOIN owner_preference_scope source ON source.owner_id=i.owner_id AND source.kind=i.scope_kind AND source.id=i.scope_id WHERE x.owner_id=?1 AND x.installation_id=?2 AND a.account_id=?3 AND a.epoch=?4 AND a.revoked_ms IS NULL AND a.bound_ms<=?5 AND r.manifest_hash=?6 AND r.reviewed_ms<=?5 AND source.live=1 AND (i.scope_kind=0 OR (i.scope_kind=1 AND i.scope_id=?7) OR (i.scope_kind=2 AND i.scope_id=?8))")
            .bind(owner).bind(&catalog.installation).bind(&catalog.account).bind(epoch).bind(at)
            .bind(catalog.manifest.as_slice()).bind(scope.workspace.as_str()).bind(scope.project.as_ref().map(ProjectId::as_str))
            .fetch_optional(&mut *tx).await?;
        let inst=inst.ok_or(Error::Stale)?;
        if uint(inst)?!=live.installation_revision{return Err(Error::Stale);}
        let head:i64=sqlx::query_scalar("SELECT coalesce(max(catalog_no),0) FROM connector_catalog_revision WHERE owner_id=? AND installation_id=? AND account_id=? AND epoch=?")
            .bind(owner).bind(&catalog.installation).bind(&catalog.account).bind(epoch).fetch_one(&mut *tx).await?;
        if uint(head)?!=expected{return Err(Error::Stale);}
        let next=expected.checked_add(1).ok_or(Error::Invalid)?;
        sqlx::query("INSERT INTO connector_catalog_revision(owner_id,installation_id,account_id,epoch,catalog_no,installation_revision,catalog_hash,observed_ms,expires_ms) VALUES(?,?,?,?,?,?,?,?,?)")
            .bind(owner).bind(&catalog.installation).bind(&catalog.account).bind(epoch).bind(int(next)?)
            .bind(inst).bind(catalog.digest.as_slice()).bind(at).bind(int(expires_ms)?).execute(&mut *tx).await?;
        for t in tools{
            sqlx::query("INSERT INTO connector_tool(owner_id,installation_id,account_id,epoch,catalog_no,tool_id,schema_hash,action) VALUES(?,?,?,?,?,?,?,?)")
                .bind(owner).bind(&catalog.installation).bind(&catalog.account).bind(epoch).bind(int(next)?)
                .bind(&t.id).bind(t.schema.as_slice()).bind(&t.action).execute(&mut *tx).await?;
        }
        sqlx::query("INSERT INTO connector_catalog_seal(owner_id,installation_id,account_id,epoch,catalog_no,sealed_ms) VALUES(?,?,?,?,?,?)")
            .bind(owner).bind(&catalog.installation).bind(&catalog.account).bind(epoch).bind(int(next)?).bind(at).execute(&mut *tx).await?;
        let result=load(&mut tx,owner,scope,catalog,now).await?;
        if result.catalog_no!=next||result.expires_ms!=expires_ms||result.tools!=tools{return Err(Error::Stale);}
        tx.commit().await?;Ok(result)
    }

    /// Exact authenticated session and latest sealed catalog only.
    pub async fn read_remote_tool_preferences(&self,uid:u32,owner:&str,scope:&SessionScope,catalog:&Catalog,now:u64)->Result<Snapshot>{
        let mut tx=self.pool.begin().await?;
        require(&mut tx,uid,owner,scope).await?;
        let result=load(&mut tx,owner,scope,catalog,now).await?;
        tx.commit().await?;Ok(result)
    }
    /// Compare the entire reviewed snapshot and append all changes in one
    /// transaction. Empty/no-op writes still check the exact live catalog.
    /// No implicit carry-over across epochs, sessions or catalog revisions.
    pub async fn commit_remote_tool_preferences(&mut self,uid:u32,owner:&str,scope:&SessionScope,catalog:&Catalog,
        expected:&Snapshot,modes:&[Mode],now:u64)->Result<Snapshot>{
        let mut tx=self.pool.begin().await?;
        require(&mut tx,uid,owner,scope).await?;
        let current=load(&mut tx,owner,scope,catalog,now).await?;
        if &current!=expected||current.tools.len()!=modes.len(){return Err(Error::Stale);}
        let mut wanted=current.clone();
        for (t,mode) in wanted.tools.iter_mut().zip(modes){
            if t.mode==*mode{continue;}
            let next=t.version.checked_add(1).ok_or(Error::Invalid)?;
            sqlx::query("INSERT INTO tool_exposure_revision(owner_id,scope_kind,scope_id,installation_id,account_id,epoch,catalog_no,tool_id,version_no,mode,recorded_ms) VALUES(?,3,?,?,?,?,?,?,?,?,?)")
                .bind(owner).bind(scope.session.as_str()).bind(&catalog.installation).bind(&catalog.account)
                .bind(int(catalog.epoch)?).bind(int(current.catalog_no)?).bind(&t.id).bind(int(next)?).bind(mode.text()).bind(int(now)?)
                .execute(&mut *tx).await?;
            t.version=next;t.mode=*mode;
        }
        let result=load(&mut tx,owner,scope,catalog,now).await?;
        if result!=wanted{return Err(Error::Stale);}
        tx.commit().await?;Ok(result)
    }
}


impl Instance{
    /// Check account authority independently of a sealed tool catalog.
    /// No credential_ref, token or execution grant is returned.
    pub async fn verify_remote_account(&self,uid:u32,owner:&str,scope:&SessionScope,
        installation:&str,account:&str,epoch:u64,manifest:Hash,now:u64)->Result<AccountObservation>{
        let mut tx=self.pool.begin().await?;
        require_session(&mut tx,uid,owner,scope).await?;
        let count:i64=sqlx::query_scalar("SELECT count(*) FROM sqlite_schema WHERE type='table' AND name IN ('extension_installation','extension_revision','extension_activation','connector_account')")
            .fetch_one(&mut *tx).await?;
        if count!=4{return Err(Error::Unsupported);}
        let live=live_account(&mut tx,owner,scope,installation,account,epoch,manifest,now).await?;
        tx.commit().await?;Ok(live)
    }
    /// Exact live owner/session/conversation/workspace/project binding.
    /// The caller must obtain UID from its authenticated transport and
    /// retain the instance lease, not infer authority from a typed ID.
    pub async fn verify_marketplace_session(&self,uid:u32,owner:&str,scope:&SessionScope)->Result<()>{
        let mut tx=self.pool.begin().await?;
        require_session(&mut tx,uid,owner,scope).await?;
        tx.commit().await?;Ok(())
    }
}
