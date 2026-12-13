//! F01/F18/F14 native Claude account registration and explicit selection.
//! No token custody, login automation, API fallback or terminal scraping.
use ai_domain::{EvidenceId,SessionId};
use ai_persistence::{BillingKind,Instance,ProviderAccountDraft,ProviderAccountKey,ProviderKind,StoreError};
use ai_provider_gateway::{AccountId,AccountKey,ProviderId,Scope,credential_broker::host,credential_vault::OsStore,
    claude::manual::{authorization::Authority,native::catalog::{self,Catalog,Selection}}};
use serde::Serialize;

#[derive(Debug)]
pub enum Error { Persistence(StoreError),Broker(host::Error),Catalog(catalog::Error),Review,ReconciliationRequired }
impl From<StoreError> for Error{fn from(e:StoreError)->Self{Self::Persistence(e)}}
impl From<host::Error> for Error{fn from(e:host::Error)->Self{Self::Broker(e)}}
impl From<catalog::Error> for Error{fn from(e:catalog::Error)->Self{Self::Catalog(e)}}

fn draft<A:Authority>(selection:&Selection<A>)->ProviderAccountDraft {
    ProviderAccountDraft{id:selection.account().account.as_str().into(),
        provider:ProviderKind::Claude,billing:BillingKind::Subscription,
        vault_ref:Some(selection.registration_ref())}
}
fn key(account:&AccountKey)->ProviderAccountKey {
    ProviderAccountKey{id:account.account.as_str().into(),epoch:1}
}
async fn scoped(db:&Instance,uid:u32,session:&SessionId,scope:&Scope)->Result<(),Error>{
    let s=db.browser_session_scope(uid,session).await?.ok_or(Error::Review)?;
    if s.owner!=scope.owner||s.workspace!=scope.workspace||Some(&s.project)!=scope.project.as_ref()
        ||s.conversation!=scope.conversation{return Err(Error::Review);}
    Ok(())
}
async fn broker_check<B:OsStore>(broker:&mut host::Service<B>,account:&AccountKey,now:u64)->Result<(),Error>{
    let inventory=broker.account_inventory(now,account,0).await?;
    if inventory.revoked||!inventory.available||broker.dispatch_held(){return Err(Error::Review);}
    Ok(())
}
/// Pinned canonical metadata for a single registered service. All fields
/// are private; no client-supplied account/registration substitution.
pub(crate) struct RegisteredBinding{
    uid:u32,
    session:SessionId,
    account:AccountKey,
    scope:Scope,
    draft:ProviderAccountDraft,
    bound_ms:u64,
    pin:ai_provider_gateway::claude::manual::authorization::Pin,
}
impl RegisteredBinding{
    pub(crate) fn pin(&self)->&ai_provider_gateway::claude::manual::authorization::Pin{&self.pin}
    pub(crate) fn session(&self)->&SessionId{&self.session}
    pub(crate) async fn verify<B:OsStore>(&self,db:&Instance,
        broker:&mut host::Service<B>,now:u64)->Result<(),Error>{
        scoped(db,self.uid,&self.session,&self.scope).await?;
        if self.bound_ms>now || !db.matches_provider_registration(self.uid,&key(&self.account),
            &self.draft,self.bound_ms).await?{
            return Err(Error::Review);
        }
        broker_check(broker,&self.account,now).await
    }
}
/// A profile catalogue is not a login catalogue. This projection does not
/// claim authorization, model access, quota, or ability to launch.
#[derive(Debug,Serialize)]
pub struct ProfileView {
    pub account:String,
    pub paths_available:bool,
    pub registered:bool,
    pub revoked:bool,
    pub reconciliation_required:bool,
    pub authorization:&'static str,
}
pub async fn inspect(db:&Instance,uid:u32,catalog:&Catalog)->Result<Vec<ProfileView>,Error>{
    let owner=db.local_owner_id(uid).await?.ok_or(Error::Review)?;
    let mut result=Vec::new();
    for p in catalog.status()?{
        if p.account.owner!=owner{return Err(Error::Review);}
        let saved=db.provider_account(uid,&key(&p.account)).await?;
        let matching=saved.as_ref().is_some_and(|s|s.provider==ProviderKind::Claude&&s.billing==BillingKind::Subscription);
        result.push(ProfileView{account:p.account.account.as_str().into(),
            paths_available:p.paths_available,registered:matching,
            revoked:saved.as_ref().is_some_and(|s|s.revoked_ms.is_some()),
            reconciliation_required:saved.is_some()&&!matching,authorization:"unverified"});
    }
    // A changed catalogue during the async read is not a valid snapshot.
    let latest=catalog.status()?;
    if latest.len()!=result.len()||latest.iter().zip(&result).any(|(p,v)|
        p.account.owner!=owner||p.account.account.as_str()!=v.account||p.paths_available!=v.paths_available){
        return Err(Error::ReconciliationRequired);
    }
    Ok(result)
}
/// Explicit registration only after Catalog::select has verified a real
/// official isolated login through the existing independent authority.
/// The exact generation is stored as an opaque correlation reference, not
/// a native credential. A reused or revoked account ID is never recycled.
pub async fn register<A:Authority,B:OsStore>(
    db:&mut Instance,uid:u32,session:&SessionId,broker:&mut host::Service<B>,
    selection:&mut Selection<A>,confirmed:bool,mut clock:impl FnMut()->u64,
)->Result<ProviderAccountKey,Error>{
    if !confirmed{return Err(Error::Review);}
    scoped(db,uid,session,selection.scope()).await?;
    let before=selection.revalidate(||Ok(clock()))?;
    broker_check(broker,selection.account(),before).await?;
    let now=selection.revalidate(||Ok(clock()))?;
    let d=draft(selection);
    let account=db.record_provider_account(uid,&d,0,now).await?;
    if account.epoch!=1||!db.matches_provider_registration(uid,&account,&d,now).await?{
        return Err(Error::ReconciliationRequired);
    }
    if selection.revalidate(||Ok(clock())).is_err(){return Err(Error::ReconciliationRequired);}
    Ok(account)
}
/// Canonical selection preserves the profile/journal lease and the same
/// native authority. Neither F01 nor F18 metadata alone proves login.
pub async fn select_registered<A:Authority,B:OsStore>(
    db:&Instance,uid:u32,session:&SessionId,broker:&mut host::Service<B>,
    mut selection:Selection<A>,mut clock:impl FnMut()->u64,
)->Result<Selection<A>,Error>{
    scoped(db,uid,session,selection.scope()).await?;
    if !db.unused_provider_session(uid,session).await?{return Err(Error::Review);}
    let before=selection.revalidate(||Ok(clock()))?;
    let account=key(selection.account());
    let saved=db.provider_account(uid,&account).await?.ok_or(Error::Review)?;
    if saved.provider!=ProviderKind::Claude||saved.billing!=BillingKind::Subscription
        ||saved.revoked_ms.is_some()||saved.bound_ms>before{return Err(Error::Review);}
    let d=draft(&selection);
    if !db.matches_provider_registration(uid,&account,&d,saved.bound_ms).await?{return Err(Error::Review);}
    broker_check(broker,selection.account(),before).await?;
    selection.revalidate(||Ok(clock()))?;
    Ok(selection)
}

/// Capture the immutable declaration after the initial selection gate.
pub(crate) async fn registered_binding<A:Authority>(db:&Instance,uid:u32,session:&SessionId,
    selection:&Selection<A>)->Result<RegisteredBinding,Error>{
    scoped(db,uid,session,selection.scope()).await?;
    let account=selection.account().clone();
    let saved=db.provider_account(uid,&key(&account)).await?.ok_or(Error::Review)?;
    let draft=draft(selection);
    if saved.provider!=ProviderKind::Claude||saved.billing!=BillingKind::Subscription
        ||saved.revoked_ms.is_some()||!db.matches_provider_registration(uid,&key(&account),
            &draft,saved.bound_ms).await?{
        return Err(Error::Review);
    }
    Ok(RegisteredBinding{uid,session:session.clone(),account,scope:selection.scope().clone(),draft,
        bound_ms:saved.bound_ms,pin:selection.observation_pin()})
}

/// Explicit reviewed revocation of a registered, idle native profile.
/// Holding Catalog excludes an active or unresolved native journal owner.
/// This is local authorization revocation, not provider-side logout.
pub struct RevokeReview {
    pub account:ProviderAccountKey,
    pub observed_ms:u64,
    pub expires_ms:u64,
    pub evidence:EvidenceId,
    pub confirmed:bool,
}
fn current_review(review:&RevokeReview,now:u64)->bool{
    review.confirmed&&review.account.epoch==1&&review.observed_ms<=now
        &&now<review.expires_ms&&review.expires_ms-review.observed_ms<=60_000
}
pub async fn revoke_idle<B:OsStore>(
    db:&mut Instance,uid:u32,catalog:&Catalog,broker:&mut host::Service<B>,
    review:&RevokeReview,mut clock:impl FnMut()->u64,
)->Result<(),Error>{
    let owner=db.local_owner_id(uid).await?.ok_or(Error::Review)?;
    let account=AccountKey{owner,provider:ProviderId::parse("claude").map_err(|_|Error::Review)?,
        account:AccountId::parse(&review.account.id).map_err(|_|Error::Review)?};
    let saved=db.provider_account(uid,&review.account).await?.ok_or(Error::Review)?;
    let start=clock();
    if !current_review(review,start)||saved.provider!=ProviderKind::Claude
        ||saved.billing!=BillingKind::Subscription||saved.revoked_ms.is_some()
        ||saved.bound_ms>start||!catalog.accounts()?.contains(&account){return Err(Error::Review);}
    broker_check(broker,&account,start).await?;
    let now=clock();
    if now<start||!current_review(review,now)||!catalog.accounts()?.contains(&account){
        return Err(Error::Review);
    }
    let stops=broker.revoke_account(now,&account).await.map_err(|_|Error::ReconciliationRequired)?;
    if !stops.is_empty(){return Err(Error::ReconciliationRequired);}
    let at=clock();
    let inventory=broker.account_inventory(at,&account,0).await.map_err(|_|Error::ReconciliationRequired)?;
    let final_now=clock();
    if at<now||final_now<at||!current_review(review,final_now)||!inventory.revoked
        ||!inventory.available||broker.dispatch_held()
        ||!catalog.accounts().map_err(|_|Error::ReconciliationRequired)?.contains(&account){
        return Err(Error::ReconciliationRequired);
    }
    db.revoke_provider_account(uid,&review.account,final_now).await.map_err(|_|Error::ReconciliationRequired)?;
    let readback=db.provider_account(uid,&review.account).await.map_err(|_|Error::ReconciliationRequired)?;
    if readback.is_none_or(|s|s.revoked_ms!=Some(final_now)){return Err(Error::ReconciliationRequired);}
    Ok(())
}
#[cfg(test)]
mod tests{
    #![allow(clippy::unwrap_used)]
    use super::*;
    #[test]
    fn revocation_confirmation_expires_and_cannot_reuse_account_epoch(){
        let mut review=RevokeReview{account:ProviderAccountKey{id:"claude-one".into(),epoch:1},
            observed_ms:10,expires_ms:20,evidence:EvidenceId::parse("confirm").unwrap(),confirmed:true};
        assert!(current_review(&review,10));assert!(current_review(&review,19));
        assert!(!current_review(&review,9));assert!(!current_review(&review,20));
        review.account.epoch=2;assert!(!current_review(&review,15));
        review.account.epoch=1;review.confirmed=false;assert!(!current_review(&review,15));
    }
}
