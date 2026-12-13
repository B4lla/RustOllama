//! F01 metadata registration after the official Codex login receipt.
//! The existing onboarding authority still owns the claim, native registry,
//! physical isolation and final activation. No OAuth secret is copied.
use ai_domain::{EvidenceId,OwnerId};
use ai_persistence::{BillingKind,Instance,ProviderAccountDraft,ProviderAccountKey,ProviderKind,StoreError};
use ai_provider_gateway as pg;
use pg::{AccountKey,credential_broker::host,credential_vault::OsStore};
use pg::lifecycle::process::{self,onboarding::{Host,JournalLogin,Registration}};
use pg::codex::profile_journal::AnchorStore;
use sha2::{Digest,Sha256};

#[derive(Debug)]
pub enum Error { Persistence(StoreError), Broker(host::Error), Review }
impl From<StoreError> for Error {
    fn from(e:StoreError)->Self {Self::Persistence(e)}
}
impl From<host::Error> for Error {
    fn from(e:host::Error)->Self {Self::Broker(e)}
}

/// Supplied by the existing independent native registrar, not by a client.
/// The opaque reference must already name the exact staged central record;
/// it is not an OAuth token, path, email or invented vault locator.
pub struct RegistryReview {
    pub account:AccountKey,
    pub profile:[u8;32],
    pub identity:[u8;32],
    pub claim:EvidenceId,
    pub receipt_evidence:EvidenceId,
    pub registry_ref:String,
    pub observed_ms:u64,
    pub expires_ms:u64,
}
fn check(registration:&Registration,review:&RegistryReview,owner:&OwnerId,now:u64)->bool {
    let receipt=&registration.receipt;
    receipt.account()==&review.account && &review.account.owner==owner
        && review.account.provider.as_str()=="codex"
        && receipt.profile_root()==review.profile && receipt.identity()==review.identity
        && registration.claim==review.claim && receipt.evidence()==&review.receipt_evidence
        && receipt.verified_ms()<=review.observed_ms && review.observed_ms<=now
        && now<review.expires_ms && review.expires_ms.saturating_sub(review.observed_ms)<=60_000
        && !review.registry_ref.is_empty() && review.registry_ref.len()<=128
        && review.registry_ref.bytes().all(|b|b.is_ascii_alphanumeric()||b"-_".contains(&b))
}
fn field(h:&mut Sha256,b:&[u8]) {h.update((b.len() as u64).to_le_bytes());h.update(b);}
fn evidence(r:&Registration,k:&ProviderAccountKey,registry_ref:&str,at:u64)->Result<EvidenceId,Error> {
    let mut h=Sha256::new();
    h.update(b"f01-codex-registration-v1");
    for s in [r.receipt.account().owner.as_str(),k.id.as_str(),r.claim.as_str(),r.receipt.evidence().as_str(),r.exit_evidence.as_str(),registry_ref] {
        field(&mut h,s.as_bytes());
    }
    h.update(k.epoch.to_le_bytes());h.update(at.to_le_bytes());h.update(r.fingerprint);
    h.update(r.receipt.profile_root());h.update(r.receipt.identity());
    let mut id=String::from("f01-codex-");
    use std::fmt::Write;
    for byte in h.finalize() {write!(&mut id,"{byte:02x}").map_err(|_|Error::Review)?;}
    EvidenceId::parse(&id).map_err(|_|Error::Review)
}

/// Stage a canonical account declaration and verify exact readback. A
/// committed row alone is NOT a ready profile. Any ambiguous write leaves
/// onboarding held; no retry or epoch recycling. F18 revocation is by
/// account identity, so new enrollment requires a fresh internal account ID.
pub async fn stage<B:OsStore>(
    db:&mut Instance,uid:u32,broker:&mut host::Service<B>,registration:&Registration,
    review:&RegistryReview,now:u64,
)->Result<EvidenceId,Error> {
    let owner=db.local_owner_id(uid).await?.ok_or(Error::Review)?;
    if !check(registration,review,&owner,now) {return Err(Error::Review);}
    let inventory=broker.account_inventory(now,&review.account,0).await?;
    if inventory.revoked || !inventory.available || broker.dispatch_held() {
        return Err(Error::Review);
    }
    let draft=ProviderAccountDraft{id:review.account.account.as_str().to_owned(),
        provider:ProviderKind::Codex,billing:BillingKind::Subscription,
        vault_ref:Some(review.registry_ref.clone())};
    let key=db.record_provider_account(uid,&draft,0,now).await?;
    if !db.matches_provider_registration(uid,&key,&draft,now).await? {return Err(Error::Review);}
    evidence(registration,&key,&review.registry_ref,now)
}

/// Compose the official owner with the asynchronous canonical stage.
/// The native registrar must first durably stage the exact central mapping,
/// and Host::confirm_registration must independently read it back with the
/// published journal anchor. These host functions are not supplied here.
/// Caller must serialize the authority and retain its durable claim.
pub async fn finish<B:OsStore,H:Host,S:AnchorStore>(
    login:&mut JournalLogin<'_,H,S>,db:&mut Instance,uid:u32,broker:&mut host::Service<B>,
    review:&RegistryReview,timeout_ms:u64,clock:impl FnMut()->u64,
)->Result<(),process::Error> {
    login.finish_async(timeout_ms,clock,async move |registration,now| {
        stage(db,uid,broker,registration,review,now).await.map_err(|_|process::Error::Review)
    }).await
}
