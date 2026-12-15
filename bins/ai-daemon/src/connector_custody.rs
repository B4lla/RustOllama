//! Trusted foreground consumer of the existing connector custody journal.
//! No new store, automatic login, token export or IPC endpoint. The caller
//! must hold the OS principal and account fence throughout the operation.
use crate::operational_policy::Effective;
use ai_persistence::{Instance,PreferenceScope,connector_vault_journal as store,remote_tool_preferences::SessionScope};
use ai_tool_broker::{
    Action, Approval, Decision, Request,
    connector_oauth::{Binding, Metadata, custody::{Book,View}, vault::{self,Plan,Reference,Vault}},
    connectors::ConnectorManager,
};

#[derive(Debug)]
pub enum Error { Denied, Expired, Journal(store::Error), Vault(vault::Error), Reconcile }

/// Reference retention is a private metadata obligation, not a second
/// credential store. The host must persist the exact opaque reference and
/// binding before OS effects so a pending locator can be recovered.
pub trait Authority {
    fn current(&mut self, binding:&Binding, settings_revision:u64)->Option<u64>;
    fn approve(&mut self,request:&Request,description:&str,deadline:u64)->Result<Approval,Error>;
    fn retain_reference(&mut self,binding:&Binding,reference:Reference)->Result<(),Error>;
}

struct Clock { last:u64, deadline:u64, blocked:bool }
impl Clock {
    fn sample(&mut self,authority:&mut impl Authority,binding:&Binding,revision:u64)->Result<u64,Error>{
        if self.blocked{return Err(Error::Expired);}
        match authority.current(binding,revision).filter(|n|*n>0&&*n>=self.last&&*n<self.deadline){
            Some(n)=>{self.last=n;Ok(n)}
            None=>{self.blocked=true;Err(Error::Expired)}
        }
    }
}

fn intent(i:vault::JournalIntent)->store::Intent{
    store::Intent{slot:i.slot,locator:i.locator,record:i.record,request:i.request,
        operation:match i.operation{
            vault::Operation::Park=>store::Operation::Park,
            vault::Operation::Take=>store::Operation::Take,
            vault::Operation::Erase=>store::Operation::Erase,
        },issued_ms:i.issued_ms,deadline_ms:i.deadline_ms,token_expires_ms:i.token_expires_ms}
}

/// Restrict parked credentials for a connector transition across all
/// affected conversations in the exact installation scope. The host must
/// enumerate every retained binding and drain OS/network/provider effects.
/// A missing binding cannot be inferred from a hash. No OS deletion occurs.
pub async fn fence_installation_slots(db:&mut Instance,uid:u32,scope:&ai_tool_broker::Scope,
    connector:&str,bindings:&[Binding],now:u64,host_quiescent:bool)->Result<usize,Error>{
    if !host_quiescent||scope.conversation.is_none()||now==0||bindings.len()>4096{return Err(Error::Denied);}
    let mut slots=std::collections::BTreeSet::new();
    for b in bindings{
        if b.scope.owner!=scope.owner||b.scope.workspace!=scope.workspace||b.scope.project!=scope.project
            ||b.scope.conversation.is_none()||b.connector!=connector{return Err(Error::Denied);}
        slots.insert(vault::custody_slot(b).map_err(Error::Vault)?);
    }
    db.invalidate_vault_slots(uid,Some(scope.owner.as_str()),&slots.into_iter().collect::<Vec<_>>(),now,true)
        .await.map_err(Error::Journal)
}

pub struct Context<'a,A>{
    db:&'a mut Instance,
    uid:u32,
    session:Option<&'a SessionScope>,
    binding:&'a Binding,
    effective:&'a Effective,
    authority:&'a mut A,
    clock:Clock,
}
impl<'a,A:Authority> Context<'a,A>{
    pub async fn new(db:&'a mut Instance,uid:u32,binding:&'a Binding,effective:&'a Effective,
        authority:&'a mut A,deadline:u64)->Result<Self,Error>{
        if binding.scope.conversation.is_none()||!effective.restrictions.credential_operations{
            return Err(Error::Denied);
        }
        let mut ctx=Self{db,uid,session:None,binding,effective,authority,clock:Clock{last:0,deadline,blocked:false}};
        ctx.current().await?;
        Ok(ctx)
    }
    /// Park/resume require the authenticated logical session. The legacy
    /// constructor remains available only for explicit orphan erasure.
    pub async fn new_authenticated(db:&'a mut Instance,uid:u32,session:&'a SessionScope,binding:&'a Binding,
        effective:&'a Effective,authority:&'a mut A,deadline:u64)->Result<Self,Error>{
        if binding.scope.conversation.as_ref()!=Some(&session.conversation)||binding.scope.workspace!=session.workspace
            ||binding.scope.project!=session.project{return Err(Error::Denied);}
        let mut ctx=Self::new(db,uid,binding,effective,authority,deadline).await?;
        ctx.session=Some(session);
        ctx.require_active_manifest().await?;
        Ok(ctx)
    }
    async fn current(&mut self)->Result<u64,Error>{
        self.clock.sample(self.authority,self.binding,self.effective.revision)?;
        let saved=self.db.operational_settings_for_owner(self.uid,self.binding.scope.owner.as_str())
            .await.map_err(|_|Error::Denied)?;
        if saved.revision!=self.effective.revision{
            self.clock.blocked=true;return Err(Error::Denied);
        }
        self.clock.sample(self.authority,self.binding,self.effective.revision)
    }
    async fn require_active_manifest(&mut self)->Result<(),Error>{
        let now=self.current().await?;
        let session=self.session.ok_or(Error::Denied)?;
        let b=self.binding;
        let live=self.db.verify_remote_account(self.uid,b.scope.owner.as_str(),session,&b.connector,&b.account,
            b.account_epoch,b.manifest,now).await;
        if live.is_err(){self.clock.blocked=true;return Err(Error::Denied);}
        let scope=&self.binding.scope;
        let preference=match &scope.project{
            Some(id)=>PreferenceScope::Project(id.clone()),
            None=>PreferenceScope::Workspace(scope.workspace.clone()),
        };
        let head=self.db.remote_installation_head(self.uid,scope.owner.as_str(),&preference,&self.binding.connector)
            .await.map_err(|_|Error::Denied)?;
        if !head.is_some_and(|h|!h.retired&&h.active.is_some_and(|r|r.manifest_hash==self.binding.manifest)){
            self.clock.blocked=true;return Err(Error::Denied);
        }
        self.current().await?;
        Ok(())
    }
    async fn authorize(&mut self,plan:Plan,expected:u64,description:&str)
        ->Result<(vault::Permit,store::Fence,u64),Error>{
        let i=intent(plan.journal_intent());
        if i.operation!=store::Operation::Erase{self.require_active_manifest().await?;}
        let deadline=self.clock.deadline.min(i.deadline_ms);
        let now=self.current().await?;
        if now>=deadline||plan.request().scope!=self.binding.scope
            ||plan.request().action!=Action::Credential
            ||self.effective.policy.decide(plan.request())!=Decision::Ask{
            return Err(Error::Denied);
        }
        let approval=self.authority.approve(plan.request(),description,deadline)?;
        if approval.expires_ms()<deadline{return Err(Error::Expired);}
        let now=self.current().await?;
        if now>=deadline{return Err(Error::Expired);}
        // A crash before the pending row leaves only an inert reference.
        // Never allow an OS effect without its exact persisted journal row.
        self.authority.retain_reference(self.binding,plan.reference())?;
        let now=self.current().await?;
        if now>=deadline{return Err(Error::Expired);}
        let fence=self.db.begin_vault_custody(self.uid,i,expected,now,true).await.map_err(Error::Journal)?;
        let dispatch=async{
            if i.operation!=store::Operation::Erase{self.require_active_manifest().await?;}
            let now=self.current().await?;
            if !self.db.vault_fence_live(self.uid,&fence,&i,now,true).await.map_err(Error::Journal)?{
                return Err(Error::Reconcile);
            }
            let now=self.current().await?;
            if now>=deadline{return Err(Error::Expired);}
            let permit=plan.authorize_journaled(&self.effective.policy,approval,self.binding,now,
                |live|intent(*live)==i).map_err(Error::Vault)?;
            Ok((permit,now))
        }.await;
        match dispatch{
            Ok((permit,now))=>Ok((permit,fence,now)),
            Err(_)=>{
                self.db.settle_vault_custody(self.uid,fence,store::Outcome::Unknown,self.clock.last,true)
                    .await.map_err(Error::Journal)?;
                Err(Error::Reconcile)
            }
        }
    }
    async fn settle(&mut self,fence:store::Fence,ack:bool,expected:store::State)->Result<u64,Error>{
        let now=self.current().await;
        let outcome=if ack&&now.is_ok(){store::Outcome::Acknowledged}else{store::Outcome::Unknown};
        let at=now.unwrap_or(self.clock.last);
        let state=self.db.settle_vault_custody(self.uid,fence,outcome,at,true).await.map_err(Error::Journal)?;
        if state!=expected{return Err(Error::Reconcile);}
        self.current().await
    }

    /// Withdraw exposure before the OS write. The reference is not
    /// published as parked until the write and journal both acknowledge.
    pub async fn park(&mut self,manager:&mut ConnectorManager,book:&mut Book,vault:&mut Vault)
        ->Result<Reference,Error>{
        let now=self.current().await?;
        self.require_active_manifest().await?;
        let now=self.current().await?.max(now);
        let plan=book.preview_park(manager,self.binding,now,true).map_err(Error::Vault)?;
        let (permit,fence,at)=self.authorize(plan,0,"Store the reviewed account in the private OS credential store").await?;
        let result=book.stage_park(manager,self.binding,vault,permit,at);
        let now=self.settle(fence,result.is_ok(),store::State::Parked).await?;
        // Never publish the parked reference as usable after activation
        // changes. The retained locator remains available for reconciliation.
        if self.require_active_manifest().await.is_err(){
            let slot=vault::custody_slot(self.binding).map_err(Error::Vault)?;
            self.db.invalidate_vault_slot(self.uid,slot,self.clock.last.max(now),true).await.map_err(Error::Journal)?;
            return Err(Error::Reconcile);
        }
        let now=self.current().await?.max(now);
        book.finish_staged_park(manager,self.binding,result.map_err(Error::Vault)?,now,true).map_err(Error::Vault)
    }

    /// The restored credential stays in an opaque staged value until the
    /// durable locator is Retired. Cancellation cannot publish it early.
    pub async fn resume(&mut self,manager:&mut ConnectorManager,book:&mut Book,vault:&mut Vault,
        metadata:&Metadata,reference:Reference,expected:u64)->Result<View,Error>{
        let now=self.current().await?;
        self.require_active_manifest().await?;
        let now=self.current().await?.max(now);
        let plan=Plan::take(self.binding,metadata,reference,now,true).map_err(Error::Vault)?;
        let (permit,fence,at)=self.authorize(plan,expected,"Resume the exact reviewed parked account").await?;
        let result=book.stage_resume_parked(manager,self.binding,metadata,vault,permit,at);
        let now=self.settle(fence,result.is_ok(),store::State::Retired).await?;
        self.require_active_manifest().await?;
        let now=self.current().await?.max(now);
        book.finish_staged_resume(manager,self.binding,result.map_err(Error::Vault)?,now,true).map_err(Error::Vault)
    }

    /// Explicit local erasure of a parked or quarantined locator. Never
    /// equate an OS deletion with revocation at the remote issuer.
    pub async fn erase(&mut self,manager:&mut ConnectorManager,book:&mut Book,vault:&mut Vault,
        reference:Reference,expected:u64)->Result<(),Error>{
        let now=self.current().await?;
        let plan=Plan::erase(self.binding,reference,now,true).map_err(Error::Vault)?;
        let (permit,fence,at)=self.authorize(plan,expected,"Erase the exact reviewed local account reference").await?;
        let result=book.stage_erase(manager,self.binding,vault,permit,at);
        let now=self.settle(fence,result.is_ok(),store::State::Retired).await?;
        book.finish_staged_erase(manager,self.binding,result.map_err(Error::Vault)?,now,true).map_err(Error::Vault)
    }
}


#[cfg(test)]
mod tests{
    #![allow(clippy::unwrap_used)]
    use super::*;
    use ai_tool_broker::Scope;

    struct TestAuthority { now:Option<u64> }
    impl Authority for TestAuthority{
        fn current(&mut self,_:&Binding,_:u64)->Option<u64>{self.now}
        fn approve(&mut self,_:&Request,_:&str,_:u64)->Result<Approval,Error>{Err(Error::Denied)}
        fn retain_reference(&mut self,_:&Binding,_:Reference)->Result<(),Error>{Err(Error::Denied)}
    }
    #[test]
    fn rollback_clock_is_terminal(){
        let binding=Binding{scope:Scope::parse_operator_scope("owner","workspace",None,"chat").unwrap(),
            connector:"example".into(),account:"account".into(),manifest:[1;32],account_epoch:1,policy_revision:1};
        let mut authority=TestAuthority{now:Some(100)};
        let mut clock=Clock{last:0,deadline:200,blocked:false};
        assert_eq!(clock.sample(&mut authority,&binding,1).unwrap(),100);
        authority.now=Some(99);
        assert!(matches!(clock.sample(&mut authority,&binding,1),Err(Error::Expired)));
        authority.now=Some(101);
        assert!(matches!(clock.sample(&mut authority,&binding,1),Err(Error::Expired)));
    }
    #[test]
    fn custody_intent_preserves_exact_record_and_operation(){
        for (operation,expected) in [
            (vault::Operation::Park,store::Operation::Park),
            (vault::Operation::Take,store::Operation::Take),
            (vault::Operation::Erase,store::Operation::Erase),
        ]{
            let original=vault::JournalIntent{slot:[1;32],locator:[2;32],record:[3;32],request:[4;32],
                operation,issued_ms:100,deadline_ms:200,token_expires_ms:300};
            let mapped=intent(original);
            assert_eq!(mapped.operation,expected);
            assert_eq!(mapped.slot,original.slot);
            assert_eq!(mapped.locator,original.locator);
            assert_eq!(mapped.record,original.record);
            assert_eq!(mapped.request,original.request);
            assert_eq!(mapped.issued_ms,original.issued_ms);
            assert_eq!(mapped.deadline_ms,original.deadline_ms);
            assert_eq!(mapped.token_expires_ms,original.token_expires_ms);
        }
    }
}
