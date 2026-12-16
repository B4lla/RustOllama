//! Explicit local cleanup of unpublished connector slots. No remote revoke,
//! automatic repair, deletion of a published account or fabricated terminal.
use super::{ProductCredentials,Error};
use ai_provider_gateway::{AccountKey,credential_broker::host::{AccountCleanup,Clock,SystemClock},
    credential_vault::{Slot,Purpose,lifecycle::Health}};
use ai_tool_broker::{Action,Approval,Policy,Request,Scope};
use sha2::{Digest,Sha256};
pub struct Review{
    request:Request,account:AccountKey,slots:Vec<Slot>,revisions:(u64,u64),
    revoked:bool,deadline:u64,
}
impl Review{
    pub fn request(&self)->&Request{&self.request}
    pub fn account(&self)->&AccountKey{&self.account}
    pub fn slot_count(&self)->usize{self.slots.len()}
    pub fn revoked(&self)->bool{self.revoked}
}
fn reference(id:[u8;32])->String{
    use std::fmt::Write as _;
    let mut s=String::from("cred_");for b in id{let _=write!(s,"{b:02x}");}s
}
fn now(floor:u64,deadline:u64)->Result<u64,Error>{
    let at=SystemClock.now_ms().map_err(Error::Host)?;
    if at<floor||at>=deadline{return Err(Error::Denied);}Ok(at)
}
impl ProductCredentials{
    pub async fn preview_connector_orphan(&mut self,scope:&Scope,account:&AccountKey,deadline:u64)
        ->Result<Review,Error>{
        let uid=ai_ipc::linux::local_uid().map_err(|_|Error::Denied)?;
        let at=now(1,deadline)?;
        if deadline-at>60_000||scope.owner!=account.owner
            ||!matches!(account.provider.as_str(),"vercel"|"neon"|"stripe"){return Err(Error::Denied);}
        let (db,broker)=self.management_parts()?;
        if broker.available()||broker.dispatch_held(){return Err(Error::Denied);}
        db.verify_live_tool_scope(uid,scope).await.map_err(Error::Store)?;
        let inventory=broker.account_inventory(at,account,0).await.map_err(Error::Host)?;
        if inventory.slots.is_empty()||inventory.slots.len()>256
            ||inventory.slots.iter().any(|s|s.slot.purpose!=Purpose::Connector||s.health==Health::Uncertain){
            return Err(Error::Denied);
        }
        // Check all generations including Deleted, because account revocation
        // is principal-wide. Never conflate a historical published identity
        // with a failed first publication.
        for s in &inventory.slots{
            db.brokered_connector_orphan_ready(uid,&scope.owner,&reference(s.slot.locator))
                .await.map_err(Error::Store)?;
        }
        let mut slots:Vec<_>=inventory.slots.into_iter().filter(|s|s.health!=Health::Deleted).map(|s|s.slot).collect();
        if slots.is_empty(){return Err(Error::Denied);}
        slots.sort_by_key(|s|(s.locator,s.generation));
        let revisions=broker.revisions();
        let mut h=Sha256::new();h.update(b"rustollama.product.mcp.orphan-cleanup.v1");
        fn field(h:&mut Sha256,s:&str){h.update((s.len() as u64).to_be_bytes());h.update(s.as_bytes());}
        for s in [scope.owner.as_str(),scope.workspace.as_str(),scope.project.as_ref().map_or("",|p|p.as_str()),
            scope.conversation.as_ref().map_or("",|c|c.as_str()),account.provider.as_str(),account.account.as_str()]{field(&mut h,s);}
        h.update(revisions.0.to_be_bytes());h.update(revisions.1.to_be_bytes());
        h.update([u8::from(inventory.revoked)]);h.update(deadline.to_be_bytes());h.update((slots.len() as u64).to_be_bytes());
        for slot in &slots{h.update(slot.locator);h.update(slot.generation.to_be_bytes());h.update(slot.expires_ms.to_be_bytes());}
        now(at,deadline)?;
        Ok(Review{request:Request{scope:scope.clone(),action:Action::Credential,fingerprint:h.finalize().into()},
            account:account.clone(),slots,revisions,revoked:inventory.revoked,deadline})
    }
    /// First review revokes the exact orphan identity, second review removes
    /// already-revoked OS slots. Never combine both in an automatic retry.
    pub async fn reconcile_connector_orphan(&mut self,review:Review,policy:&Policy,approval:Approval)
        ->Result<usize,Error>{
        let scope=review.request.scope.clone();
        let current=self.preview_connector_orphan(&scope,&review.account,review.deadline).await?;
        if current.request!=review.request||current.slots!=review.slots||current.revisions!=review.revisions
            ||current.revoked!=review.revoked||review.deadline>approval.expires_ms(){return Err(Error::Denied);}
        let at=now(1,review.deadline)?;
        ai_tool_broker::installation_journal::require_review(&review.request,policy,approval,at).map_err(|_|Error::Denied)?;
        let uid=ai_ipc::linux::local_uid().map_err(|_|Error::Denied)?;
        let (db,broker)=self.management_parts()?;
        if broker.available()||broker.dispatch_held()||broker.revisions()!=review.revisions{return Err(Error::Denied);}
        for slot in &review.slots{
            db.brokered_connector_orphan_ready(uid,&scope.owner,&reference(slot.locator)).await.map_err(Error::Store)?;
        }
        let fresh=now(at,review.deadline)?;
        if !review.revoked{
            let stops=broker.revoke_account(fresh,&review.account).await.map_err(Error::Host)?;
            broker.deliver_registered_stops().map_err(Error::Host)?;
            if !stops.is_empty(){return Err(Error::Denied);}
            return Ok(0);
        }
        let plan:AccountCleanup=broker.plan_account_cleanup(fresh,&review.account).await.map_err(Error::Host)?;
        let mut actual=plan.slots().to_vec();actual.sort_by_key(|s|(s.locator,s.generation));
        if actual!=review.slots||broker.revisions()!=review.revisions{return Err(Error::Denied);}
        now(fresh,review.deadline)?;
        // Existing F18 journal owns physical deletion and uncertain effects.
        broker.cleanup_account(fresh,plan,true).await.map_err(Error::Host)
    }
}
