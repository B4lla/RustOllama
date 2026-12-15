//! F01 dispatch completion and inspection on the existing leased Instance.
//! Requires the F01 journal/catalog schema (0018/0031/0032). No new DDL,
//! separate SQLite file, credentials, or executable grant. Missing schema
//! fails closed. The authenticated daemon must serialize authority/lease,
//! fresh effective policy and F18 evidence with these calls.
use crate::{Instance, Result, StoreError};
use ai_tool_broker::{Scope, connectors::{Environment, invocation::{Outcome, Output,
    dispatcher::f01::{Reservation, action_code}}}};
use sha2::{Digest,Sha256};
use sqlx::{Sqlite, Transaction};

#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum State { Pending, DispatchIntent, Unknown, Succeeded, Failed, Cancelled, Denied }
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum Classification { Succeeded, Failed, Cancelled }
impl Classification {
    pub(super) fn code(self)-> &'static str {
        match self { Self::Succeeded=>"succeeded",Self::Failed=>"failed",Self::Cancelled=>"cancelled" }
    }
    pub(super) fn from_outcome(value:Outcome)->Result<Self> {
        match value { Outcome::Completed=>Ok(Self::Succeeded),Outcome::FailedClean=>Ok(Self::Failed),
            Outcome::CancelledClean=>Ok(Self::Cancelled),Outcome::Ambiguous=>Err(StoreError::InvalidEvent) }
    }
}
fn state(s:&str)->Result<State>{
    match s {
        "pending"=>Ok(State::Pending),"dispatch_intent"=>Ok(State::DispatchIntent),
        "unknown"=>Ok(State::Unknown),"succeeded"=>Ok(State::Succeeded),
        "failed"=>Ok(State::Failed),"cancelled"=>Ok(State::Cancelled),
        "denied"=>Ok(State::Denied),_=>Err(StoreError::Integrity)
    }
}
fn int(n:u64)->Result<i64>{i64::try_from(n).map_err(|_|StoreError::IntegerRange)}
fn environment(v:Environment)-> &'static str{
    match v {Environment::Development=>"development",Environment::Test=>"test",Environment::Production=>"production"}
}
fn hex(hash:[u8;32])->String{
    use std::fmt::Write;
    let mut s=String::with_capacity(64);
    for b in hash {let _=write!(s,"{b:02x}");}
    s
}
pub(super) fn validate(r:&Reservation)->Result<()> {
    let i=&r.intent;let p=&r.live;let h=hex(i.review.request.fingerprint);
    if i.scope!=p.scope||i.run!=p.run||i.review.request.scope!=i.scope
        ||i.scope.conversation.is_none()||i.target_sha256!=p.binding.target_sha256
        ||i.key.connector!=p.binding.key.connector||i.key.account!=p.binding.key.account
        ||p.permission_revision!=i.permission_revision
        ||p.binding.policy_revision==0||p.binding.manifest_sha256==[0;32]
        ||p.policy_hash==[0;32]||i.review.schema_sha256==[0;32]||i.review.arguments_sha256==[0;32]
        ||i.target_sha256==[0;32]||i.review.id==0||i.review.turn==0
        ||r.call_id!=format!("call_{h}")||r.idempotency_key!=format!("mcp_{h}")
        ||r.approval_id!=format!("approval_{h}")||r.created_ms!=i.approval_issued_ms
        ||r.dispatch_ms<r.created_ms||r.dispatch_ms>=i.approval_expires_ms
        ||i.approval_expires_ms>i.review.deadline_ms||i.review.request.fingerprint==[0;32]
        ||[p.account_epoch,p.catalog_no,p.activation_version,p.exposure_version].contains(&0){
        return Err(StoreError::InvalidEvent);
    }
    Ok(())
}
/// Compare the complete original declaration and durable connector binding,
/// including manifest identity and historical session/run. Do not require
/// current exposure here: revocation must not erase a historical hold.
pub(super) async fn exact(tx:&mut Transaction<'_,Sqlite>,uid:u32,r:&Reservation)->Result<State>{
    validate(r)?;
    let i=&r.intent;let p=&r.live;
    let chat=i.scope.conversation.as_ref().ok_or(StoreError::InvalidScope)?;
    let row:Option<String>=sqlx::query_scalar(
        "SELECT s.state FROM tool_call_intent i
        JOIN tool_call_status s USING(owner_id,call_id)
        JOIN connector_call_binding b USING(owner_id,call_id)
        JOIN connector_catalog_revision c USING(owner_id,installation_id,account_id,epoch,catalog_no)
        JOIN extension_revision m ON m.owner_id=c.owner_id AND m.installation_id=c.installation_id AND m.revision_no=c.installation_revision
        JOIN run_session rs ON rs.owner_id=i.owner_id AND rs.run_id=i.run_id AND rs.session_id=i.session_id
        JOIN conversation_session cs ON cs.owner_id=i.owner_id AND cs.session_id=i.session_id
        JOIN local_owner l ON l.owner_id=i.owner_id
        WHERE l.linux_uid=?1 AND i.owner_id=?2 AND cs.conversation_id=?3 AND i.run_id=?4 AND i.session_id=?5
        AND i.call_id=?6 AND i.idempotency_key=?7 AND i.tool_id=?8 AND i.action=?9
        AND i.schema_hash=?10 AND i.args_hash=?11 AND i.target_hash=?12 AND i.effective_policy_hash=?13
        AND i.workspace_revision_hash IS ?14 AND i.account_epoch=?15 AND i.created_ms=?16 AND i.deadline_ms=?17
        AND b.installation_id=?18 AND b.account_id=?19 AND b.epoch=?15 AND b.catalog_no=?20 AND b.tool_id=?8
        AND b.activation_version=?21 AND b.exposure_version=?22 AND b.environment=?23 AND b.profile=1
        AND m.manifest_hash=?24 AND m.version_label=?25")
        .bind(i64::from(uid)).bind(i.scope.owner.as_str()).bind(chat.as_str()).bind(i.run.as_str())
        .bind(p.session.as_str()).bind(&r.call_id).bind(&r.idempotency_key).bind(&p.tool_id)
        .bind(action_code(i.review.request.action)).bind(i.review.schema_sha256.as_slice())
        .bind(i.review.arguments_sha256.as_slice()).bind(i.target_sha256.as_slice()).bind(p.policy_hash.as_slice())
        .bind(p.workspace_revision.as_ref().map(|h|h.as_slice())).bind(int(p.account_epoch)?)
        .bind(int(r.created_ms)?).bind(int(i.review.deadline_ms)?).bind(&p.installation_id)
        .bind(&p.account_id).bind(int(p.catalog_no)?).bind(int(p.activation_version)?)
        .bind(int(p.exposure_version)?).bind(environment(p.binding.environment))
        .bind(p.binding.manifest_sha256.as_slice()).bind(&i.key.version)
        .fetch_optional(&mut **tx).await?;
    state(&row.ok_or(StoreError::InvalidEvent)?)
}
pub(super) async fn exact_approval(tx:&mut Transaction<'_,Sqlite>,r:&Reservation)->Result<()>{
    let i=&r.intent;
    let yes:i64=sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM tool_approval a JOIN tool_call_event e ON e.owner_id=a.owner_id
          AND e.call_id=a.call_id AND e.approval_id=a.approval_id AND e.seq=1
          WHERE a.owner_id=? AND a.call_id=? AND a.approval_id=? AND a.actor_ref=? AND a.decision='approved'
          AND a.issued_ms=? AND a.expires_ms=? AND e.state='dispatch_intent' AND e.recorded_ms=?)")
        .bind(i.scope.owner.as_str()).bind(&r.call_id).bind(&r.approval_id).bind(&r.live.actor_ref)
        .bind(int(i.approval_issued_ms)?).bind(int(i.approval_expires_ms)?).bind(int(r.dispatch_ms)?)
        .fetch_one(&mut **tx).await?;
    if yes!=1{return Err(StoreError::InvalidEvent);} Ok(())
}
pub(super) async fn live(tx:&mut Transaction<'_,Sqlite>,r:&Reservation,now:u64)->Result<()>{
    let i=&r.intent;let p=&r.live;let at=int(now)?;
    if now<r.dispatch_ms||now>=i.approval_expires_ms||now>=i.review.deadline_ms{return Err(StoreError::InvalidEvent);}
    exact_approval(tx,r).await?;
    // Unbound conversations are intentionally denied until F01 provides
    // authoritative workspace membership for them.
    let yes:i64=sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM connector_call_current c
         JOIN tool_call_intent i USING(owner_id,call_id) JOIN run r USING(owner_id,run_id)
         JOIN connector_call_binding b ON b.owner_id=c.owner_id AND b.call_id=c.call_id
         JOIN connector_catalog_revision catalog ON catalog.owner_id=b.owner_id AND catalog.installation_id=b.installation_id
           AND catalog.account_id=b.account_id AND catalog.epoch=b.epoch AND catalog.catalog_no=b.catalog_no
         JOIN owner_preference_scope s ON s.owner_id=i.owner_id AND s.kind=3 AND s.id=i.session_id
         WHERE c.owner_id=?1 AND c.call_id=?2 AND c.session_id=?3
         AND s.live=1 AND s.workspace_id=?4 AND s.project_id IS ?5
         AND r.state NOT IN ('completed','failed','cancelled','interrupted') AND r.last_ms<=?6
         AND c.bound_ms<=?6 AND c.sealed_ms<=?6 AND c.activation_ms<=?6 AND catalog.observed_ms>=c.activation_ms AND c.exposure_ms<=?6
         AND c.schema_ms<=?6 AND catalog.observed_ms<=?6 AND c.expires_ms>?6
         AND b.epoch=(SELECT max(a.epoch) FROM connector_account a WHERE a.owner_id=b.owner_id AND a.installation_id=b.installation_id AND a.account_id=b.account_id))")
        .bind(i.scope.owner.as_str()).bind(&r.call_id).bind(p.session.as_str())
        .bind(i.scope.workspace.as_str()).bind(i.scope.project.as_ref().map(|v|v.as_str()))
        .bind(at).fetch_one(&mut **tx).await?;
    if yes!=1{return Err(StoreError::InvalidEvent);} Ok(())
}
pub(super) fn evidence(r:&Reservation,o:&Output,classification:Classification)->Result<[u8;32]>{
    if o.call!=r.intent.review.id||o.fingerprint!=r.intent.review.request.fingerprint
        ||o.output_bytes>256*1024{return Err(StoreError::InvalidEvent);}
    let mut h=Sha256::new();
    h.update(b"f01-mcp-terminal-evidence-v1");
    h.update(o.fingerprint);h.update(o.call.to_be_bytes());
    h.update((o.evidence.as_str().len() as u64).to_be_bytes());h.update(o.evidence.as_str().as_bytes());
    h.update(o.output_sha256);h.update((o.output_bytes as u64).to_be_bytes());
    h.update(classification.code().as_bytes());
    Ok(h.finalize().into())
}
pub(super) async fn append(tx:&mut Transaction<'_,Sqlite>,r:&Reservation,from:&str,to:&str,seq:i64,now:u64,
    evidence:Option<[u8;32]>)->Result<()>{
    if now<r.dispatch_ms{return Err(StoreError::AuthorityTransition);}
    let changed=sqlx::query(
        "INSERT INTO tool_call_event(owner_id,call_id,seq,state,recorded_ms,evidence_hash)
         SELECT owner_id,call_id,?1,?2,?3,?4 FROM tool_call_status WHERE owner_id=?5 AND call_id=?6 AND state=?7")
        .bind(seq).bind(to).bind(int(now)?).bind(evidence.as_ref().map(|h|h.as_slice()))
        .bind(r.intent.scope.owner.as_str()).bind(&r.call_id).bind(from).execute(&mut **tx).await?;
    if changed.rows_affected()!=1{return Err(StoreError::InvalidEvent);} Ok(())
}
impl Instance {
    /// Across all sessions/runs of one authenticated conversation. An
    /// abandoned pending or unknown declaration blocks further execution.
    /// No implicit recovery on restart.
    pub async fn connector_dispatch_clear(&self,uid:u32,scope:&Scope)->Result<bool>{
        self.verify_live_tool_scope(uid,scope).await?;
        let chat=scope.conversation.as_ref().ok_or(StoreError::InvalidScope)?;
        let mut tx=self.pool.begin().await?;
        let owner:i64=sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM local_owner l JOIN conversation c USING(owner_id)
             JOIN conversation_session cs USING(owner_id,conversation_id)
             JOIN owner_preference_scope s ON s.owner_id=cs.owner_id AND s.kind=3 AND s.id=cs.session_id
             WHERE l.linux_uid=? AND l.owner_id=? AND c.conversation_id=? AND s.live=1
             AND s.workspace_id=? AND s.project_id IS ?)")
            .bind(i64::from(uid)).bind(scope.owner.as_str()).bind(chat.as_str()).bind(scope.workspace.as_str())
            .bind(scope.project.as_ref().map(|v|v.as_str())).fetch_one(&mut *tx).await?;
        if owner!=1{return Err(StoreError::InvalidScope);}
        let unresolved:i64=sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM tool_call_intent i JOIN tool_call_status s USING(owner_id,call_id)
             JOIN conversation_session cs USING(owner_id,session_id)
             WHERE i.owner_id=? AND cs.conversation_id=? AND s.state IN ('pending','dispatch_intent','unknown'))")
            .bind(scope.owner.as_str()).bind(chat.as_str()).fetch_one(&mut *tx).await?;
        tx.commit().await?;Ok(unresolved==0)
    }
    /// Exact database fence only, not a live effective-policy or F18 check.
    pub async fn connector_dispatch_active(&self,uid:u32,r:&Reservation,now:u64)->Result<()>{
        let mut tx=self.pool.begin().await?;
        if exact(&mut tx,uid,r).await?!=State::DispatchIntent{return Err(StoreError::InvalidEvent);}
        live(&mut tx,r,now).await?;
        tx.commit().await?;Ok(())
    }
    /// Mark actual reserved dispatch Unknown. A partial pending declaration
    /// stays unresolved; never manufacture a dispatch or overwrite terminal.
    pub async fn connector_dispatch_unknown(&self,uid:u32,r:&Reservation,now:u64)->Result<()>{
        let mut tx=self.pool.begin().await?;
        let current=exact(&mut tx,uid,r).await?;
        exact_approval(&mut tx,r).await?;
        match current{
            State::Unknown=>{},
            State::DispatchIntent=>append(&mut tx,r,"dispatch_intent","unknown",2,now,None).await?,
            _=>return Err(StoreError::InvalidEvent)
        }
        tx.commit().await?;Ok(())
    }
    /// Called by the authenticated host ONLY after independent effects
    /// evidence and current F01/F18 policy verification. Does not grant
    /// authority or infer success from a server response.
    pub async fn connector_dispatch_terminal(&self,uid:u32,r:&Reservation,o:&Output,now:u64)->Result<()>{
        let class=Classification::from_outcome(o.outcome)?;
        let hash=evidence(r,o,class)?;
        let mut tx=self.pool.begin().await?;
        if exact(&mut tx,uid,r).await?!=State::DispatchIntent{return Err(StoreError::InvalidEvent);}
        live(&mut tx,r,now).await?;
        append(&mut tx,r,"dispatch_intent",class.code(),2,now,Some(hash)).await?;
        tx.commit().await?;Ok(())
    }
    /// Explicit offline/host recovery of the original Unknown effect.
    /// Classification must come from independently established evidence,
    /// not from the fact that Gate marks an outcome Ambiguous. No replay.
    pub async fn connector_dispatch_reconcile(&self,uid:u32,r:&Reservation,o:&Output,
        class:Classification,now:u64)->Result<()>{
        if o.outcome!=Outcome::Ambiguous{return Err(StoreError::InvalidEvent);}
        let hash=evidence(r,o,class)?;
        let mut tx=self.pool.begin().await?;
        if exact(&mut tx,uid,r).await?!=State::Unknown{return Err(StoreError::InvalidEvent);}
        exact_approval(&mut tx,r).await?;
        append(&mut tx,r,"unknown",class.code(),3,now,Some(hash)).await?;
        tx.commit().await?;Ok(())
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn ambiguous_is_not_a_terminal_class(){
        assert_eq!(Classification::from_outcome(Outcome::Completed).ok(),Some(Classification::Succeeded));
        assert_eq!(Classification::from_outcome(Outcome::FailedClean).ok(),Some(Classification::Failed));
        assert_eq!(Classification::from_outcome(Outcome::CancelledClean).ok(),Some(Classification::Cancelled));
        assert!(Classification::from_outcome(Outcome::Ambiguous).is_err());
    }
    #[test]
    fn unknown_and_pending_are_distinct(){
        assert_eq!(state("unknown").ok(),Some(State::Unknown));
        assert_eq!(state("pending").ok(),Some(State::Pending));
        assert!(state("resolved").is_err());
    }
}
