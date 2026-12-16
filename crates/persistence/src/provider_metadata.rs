//! Offline provider account, capability, session and usage declarations.
//! No login, network, automatic routing, API usage or authenticated receipts.
use crate::cas_metadata::{decode_hash, valid_hash, valid_id};
use crate::scheduled_jobs::{int, owner, uint};
use crate::{Instance, PreferenceScope, Result, StoreError, TokenObservation};
use ai_domain::{RunId, SessionId};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProviderKind {
    Codex,
    Claude,
    Local,
    Other,
}
impl ProviderKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Codex => "codex",
            Self::Claude => "claude",
            Self::Local => "local",
            Self::Other => "other",
        }
    }
    pub(super) fn parse(s: &str) -> Result<Self> {
        match s {
            "codex" => Ok(Self::Codex),
            "claude" => Ok(Self::Claude),
            "local" => Ok(Self::Local),
            "other" => Ok(Self::Other),
            _ => Err(StoreError::Integrity),
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BillingKind {
    Subscription,
    Local,
    Api,
}
impl BillingKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Subscription => "subscription",
            Self::Local => "local",
            Self::Api => "api",
        }
    }
    fn parse(s: &str) -> Result<Self> {
        match s {
            "subscription" => Ok(Self::Subscription),
            "local" => Ok(Self::Local),
            "api" => Ok(Self::Api),
            _ => Err(StoreError::Integrity),
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderAccountKey {
    pub id: String,
    pub epoch: u64,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderAccountDraft {
    pub id: String,
    pub provider: ProviderKind,
    pub billing: BillingKind,
    pub vault_ref: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderAccountSummary {
    pub key: ProviderAccountKey,
    pub provider: ProviderKind,
    pub billing: BillingKind,
    pub bound_ms: u64,
    pub revoked_ms: Option<u64>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderAccountPage {
    pub records: Vec<ProviderAccountSummary>,
    pub next: Option<ProviderAccountKey>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapabilityDraft {
    pub adapter_version: String,
    pub hash: [u8; 32],
    pub expires_ms: Option<u64>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapabilityRecord {
    pub revision: u64,
    pub hash: [u8; 32],
    pub adapter_version: String,
    pub observed_ms: u64,
    pub expires_ms: Option<u64>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderBinding {
    pub account: ProviderAccountKey,
    pub capability_revision: u64,
    pub thread_ref: String,
    pub created_ms: u64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UsageMetric {
    Input,
    Output,
    Cached,
    Context,
    Billed,
}
impl UsageMetric {
    fn as_str(self) -> &'static str {
        match self {
            Self::Input => "input_tokens",
            Self::Output => "output_tokens",
            Self::Cached => "cached_tokens",
            Self::Context => "context_tokens",
            Self::Billed => "billed_tokens",
        }
    }
    fn parse(s: &str) -> Result<Self> {
        match s {
            "input_tokens" => Ok(Self::Input),
            "output_tokens" => Ok(Self::Output),
            "cached_tokens" => Ok(Self::Cached),
            "context_tokens" => Ok(Self::Context),
            "billed_tokens" => Ok(Self::Billed),
            _ => Err(StoreError::Integrity),
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsageDraft {
    pub metric: UsageMetric,
    pub observation: TokenObservation,
    pub evidence_ref: String,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsageRecord {
    pub sequence: u64,
    pub metric: UsageMetric,
    pub observation: TokenObservation,
    pub recorded_ms: u64,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsagePage {
    pub records: Vec<UsageRecord>,
    pub next: Option<u64>,
}
fn native_reference(hash: [u8; 32]) -> Result<String> {
    if !valid_hash(&hash) {
        return Err(StoreError::ProviderTransition);
    }
    Ok(format!(
        "native-{}",
        hash.iter()
            .map(|b| format!("{b:02x}"))
            .collect::<Vec<_>>()
            .join("")
    ))
}
fn valid_key(k: &ProviderAccountKey) -> bool {
    valid_id(&k.id) && k.epoch > 0
}
fn next(current: i64, expected: u64) -> Result<i64> {
    if current != int(expected)? {
        return Err(StoreError::ProviderTransition);
    }
    current.checked_add(1).ok_or(StoreError::IntegerRange)
}
enum NativeOwner<'a> {
    Linux(u32),
    #[cfg(all(windows,feature="credential-windows"))]
    Windows(&'a ai_provider_gateway::claude::manual::native::catalog::windows::principal::Principal),
    #[cfg(not(all(windows,feature="credential-windows")))]
    _Lifetime(std::marker::PhantomData<&'a ()>),
}
async fn native_owner(tx:&mut sqlx::Transaction<'_,sqlx::Sqlite>, access:NativeOwner<'_>)->Result<String>{
    match access{
        NativeOwner::Linux(uid)=>owner(tx,uid,&PreferenceScope::Global).await,
        #[cfg(all(windows,feature="credential-windows"))]
        NativeOwner::Windows(principal)=>{
            principal.recheck().map_err(|_|StoreError::OwnerBinding)?;
            let id:Option<String>=sqlx::query_scalar("SELECT owner_id FROM local_windows_owner WHERE singleton=1 AND owner_id=? AND NOT EXISTS(SELECT 1 FROM local_owner)")
                .bind(principal.owner().as_str()).fetch_optional(&mut **tx).await?;
            id.ok_or(StoreError::OwnerBinding)
        }
        #[cfg(not(all(windows,feature="credential-windows")))]
        NativeOwner::_Lifetime(_)=>Err(StoreError::OwnerBinding),
    }
}
impl Instance {
    /// API accounts may be inventoried, but cannot bind a session or turn.
    /// Only opaque vault reference, never a secret; no provider contact.
    pub async fn record_provider_account(
        &mut self,
        uid: u32,
        d: &ProviderAccountDraft,
        expected_epoch: u64,
        now: u64,
    ) -> Result<ProviderAccountKey> {
        let local = d.provider == ProviderKind::Local;
        if !valid_id(&d.id)
            || local != (d.billing == BillingKind::Local)
            || local != d.vault_ref.is_none()
            || d.vault_ref
                .as_deref()
                .is_some_and(|r| !valid_id(r) || r.starts_with("native-"))
        {
            return Err(StoreError::ProviderTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Global).await?;
        let current:i64=sqlx::query_scalar("SELECT coalesce(max(epoch),0) FROM provider_account_epoch WHERE owner_id=? AND account_id=?").bind(&owner).bind(&d.id).fetch_one(&mut *tx).await?;
        let epoch = next(current, expected_epoch)?;
        sqlx::query("INSERT INTO provider_account_epoch(owner_id,account_id,epoch,provider,billing_kind,credential_ref,bound_ms) VALUES(?,?,?,?,?,?,?)")
            .bind(&owner).bind(&d.id).bind(epoch).bind(d.provider.as_str()).bind(d.billing.as_str()).bind(d.vault_ref.as_deref()).bind(int(now)?).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(ProviderAccountKey {
            id: d.id.clone(),
            epoch: uint(epoch)?,
        })
    }
    /// Persist an independently reviewed native subscription account identity.
    /// The digest is an opaque non-secret host binding, not a credential.
    /// An exact retry is allowed only at the expected successor epoch, and
    /// a previously revoked native identity cannot be silently reactivated.
    pub async fn record_native_provider_account(
        &self,
        uid: u32,
        id: &str,
        provider: ProviderKind,
        expected_epoch: u64,
        proof: [u8; 32],
        now: u64,
    ) -> Result<ProviderAccountKey> {
        self.record_native_provider_account_for(NativeOwner::Linux(uid),id,provider,expected_epoch,proof,now).await
    }
    async fn record_native_provider_account_for(
        &self,
        access:NativeOwner<'_>,
        id: &str,
        provider: ProviderKind,
        expected_epoch: u64,
        proof: [u8; 32],
        now: u64,
    )->Result<ProviderAccountKey>{
        if !valid_id(id) || !matches!(provider, ProviderKind::Codex | ProviderKind::Claude) {
            return Err(StoreError::ProviderTransition);
        }
        let reference = native_reference(proof)?;
        let mut tx = self.pool.begin().await?;
        let owner = native_owner(&mut tx, access).await?;
        let current:i64=sqlx::query_scalar("SELECT coalesce(max(epoch),0) FROM provider_account_epoch WHERE owner_id=? AND account_id=?")
            .bind(&owner).bind(id).fetch_one(&mut *tx).await?;
        let target = expected_epoch
            .checked_add(1)
            .ok_or(StoreError::IntegerRange)?;
        if current == int(target)? {
            let exact:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM provider_account_epoch WHERE owner_id=? AND account_id=? AND epoch=? AND provider=? AND billing_kind='subscription' AND credential_ref=? AND revoked_ms IS NULL AND bound_ms<=?)")
                .bind(&owner).bind(id).bind(current).bind(provider.as_str()).bind(&reference).bind(int(now)?).fetch_one(&mut *tx).await?;
            if exact != 1 {
                return Err(StoreError::ProviderTransition);
            }
        } else {
            let epoch = next(current, expected_epoch)?;
            let reused:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM provider_account_epoch WHERE owner_id=? AND (credential_ref=? OR (account_id=? AND provider<>?)))")
                .bind(&owner).bind(&reference).bind(id).bind(provider.as_str()).fetch_one(&mut *tx).await?;
            if reused != 0 {
                return Err(StoreError::ProviderTransition);
            }
            sqlx::query("INSERT INTO provider_account_epoch(owner_id,account_id,epoch,provider,billing_kind,credential_ref,bound_ms) VALUES(?,?,?,?,?,?,?)")
                .bind(&owner).bind(id).bind(epoch).bind(provider.as_str()).bind("subscription").bind(&reference).bind(int(now)?).execute(&mut *tx).await?;
        }
        tx.commit().await?;
        Ok(ProviderAccountKey {
            id: id.into(),
            epoch: target,
        })
    }
    /// Exact match, including revoked historical epoch for safe logout
    /// reconciliation. Never returns the stored reference or grants access.
    pub async fn match_native_provider_account(
        &self,
        uid: u32,
        k: &ProviderAccountKey,
        provider: ProviderKind,
        proof: [u8; 32],
    ) -> Result<Option<ProviderAccountSummary>> {
        self.match_native_provider_account_for(NativeOwner::Linux(uid),k,provider,proof).await
    }
    async fn match_native_provider_account_for(
        &self,
        access:NativeOwner<'_>,
        k: &ProviderAccountKey,
        provider: ProviderKind,
        proof: [u8; 32],
    )->Result<Option<ProviderAccountSummary>>{
        if !valid_key(k) || !matches!(provider, ProviderKind::Codex | ProviderKind::Claude) {
            return Err(StoreError::ProviderTransition);
        }
        let reference = native_reference(proof)?;
        let mut tx = self.pool.begin().await?;
        let owner = native_owner(&mut tx, access).await?;
        let row:Option<(i64,Option<i64>)>=sqlx::query_as("SELECT bound_ms,revoked_ms FROM provider_account_epoch WHERE owner_id=? AND account_id=? AND epoch=? AND provider=? AND billing_kind='subscription' AND credential_ref=?")
            .bind(&owner).bind(&k.id).bind(int(k.epoch)?).bind(provider.as_str()).bind(reference).fetch_optional(&mut *tx).await?;
        let result = row
            .map(|(bound, revoked)| {
                Ok::<_, StoreError>(ProviderAccountSummary {
                    key: k.clone(),
                    provider,
                    billing: BillingKind::Subscription,
                    bound_ms: uint(bound)?,
                    revoked_ms: revoked.map(uint).transpose()?,
                })
            })
            .transpose()?;
        tx.commit().await?;
        Ok(result)
    }
    pub async fn revoke_provider_account(
        &self,
        uid: u32,
        k: &ProviderAccountKey,
        now: u64,
    ) -> Result<()> {
        if !valid_key(k) {
            return Err(StoreError::ProviderTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Global).await?;
        let n=sqlx::query("UPDATE provider_account_epoch SET revoked_ms=? WHERE owner_id=? AND account_id=? AND epoch=? AND revoked_ms IS NULL")
            .bind(int(now)?).bind(&owner).bind(&k.id).bind(int(k.epoch)?).execute(&mut *tx).await?.rows_affected();
        if n != 1 {
            return Err(StoreError::ProviderTransition);
        }
        tx.commit().await?;
        Ok(())
    }
    /// Exact owner/account/epoch lookup; never exposes the credential reference.
    pub async fn provider_account(
        &self,
        uid: u32,
        k: &ProviderAccountKey,
    ) -> Result<Option<ProviderAccountSummary>> {
        self.provider_account_for(NativeOwner::Linux(uid),k).await
    }
    async fn provider_account_for(&self,access:NativeOwner<'_>,
        k: &ProviderAccountKey,
    )->Result<Option<ProviderAccountSummary>>{
        if !valid_key(k) {
            return Err(StoreError::ProviderTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = native_owner(&mut tx, access).await?;
        let row:Option<(String,String,i64,Option<i64>)>=sqlx::query_as("SELECT provider,billing_kind,bound_ms,revoked_ms FROM provider_account_epoch WHERE owner_id=? AND account_id=? AND epoch=?")
            .bind(&owner).bind(&k.id).bind(int(k.epoch)?).fetch_optional(&mut *tx).await?;
        let record = row
            .map(|(p, b, t, r)| {
                if r.is_some_and(|x| x < t) {
                    return Err(StoreError::Integrity);
                }
                Ok(ProviderAccountSummary {
                    key: k.clone(),
                    provider: ProviderKind::parse(&p)?,
                    billing: BillingKind::parse(&b)?,
                    bound_ms: uint(t)?,
                    revoked_ms: r.map(uint).transpose()?,
                })
            })
            .transpose()?;
        tx.commit().await?;
        Ok(record)
    }
    /// Confirm the exact immutable registration staged by a trusted host.
    /// No retrieval of the opaque vault reference; no login or grant.
    pub async fn matches_provider_registration(
        &self,
        uid: u32,
        k: &ProviderAccountKey,
        d: &ProviderAccountDraft,
        bound_ms: u64,
    ) -> Result<bool> {
        if !valid_key(k) || k.id != d.id || d.vault_ref.as_deref().is_some_and(|r| !valid_id(r)) {
            return Err(StoreError::ProviderTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Global).await?;
        let yes:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM provider_account_epoch WHERE owner_id=? AND account_id=? AND epoch=? AND provider=? AND billing_kind=? AND credential_ref IS ? AND bound_ms=? AND revoked_ms IS NULL)")
            .bind(&owner).bind(&k.id).bind(int(k.epoch)?).bind(d.provider.as_str()).bind(d.billing.as_str()).bind(d.vault_ref.as_deref()).bind(int(bound_ms)?).fetch_one(&mut *tx).await?;
        tx.commit().await?;
        Ok(yes == 1)
    }
    pub async fn list_provider_accounts(
        &self,
        uid: u32,
        after: Option<&ProviderAccountKey>,
        limit: u32,
    ) -> Result<ProviderAccountPage> {
        self.list_provider_accounts_for(NativeOwner::Linux(uid),after,limit).await
    }
    async fn list_provider_accounts_for(&self,access:NativeOwner<'_>,
        after: Option<&ProviderAccountKey>,
        limit: u32,
    )->Result<ProviderAccountPage>{
        if !(1..=64).contains(&limit) || after.is_some_and(|k| !valid_key(k)) {
            return Err(StoreError::ProviderTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = native_owner(&mut tx, access).await?;
        let rows:Vec<(String,i64,String,String,i64,Option<i64>)>=sqlx::query_as("SELECT account_id,epoch,provider,billing_kind,bound_ms,revoked_ms FROM provider_account_epoch WHERE owner_id=?1 AND (account_id>?2 OR (account_id=?2 AND epoch>?3)) ORDER BY account_id,epoch LIMIT ?4")
            .bind(&owner).bind(after.map_or("",|k|k.id.as_str())).bind(int(after.map_or(0,|k|k.epoch))?).bind(i64::from(limit)+1).fetch_all(&mut *tx).await?;
        let mut records = Vec::new();
        for (id, epoch, p, b, bound, revoked) in rows {
            if !valid_id(&id) || epoch <= 0 || revoked.is_some_and(|r| r < bound) {
                return Err(StoreError::Integrity);
            }
            records.push(ProviderAccountSummary {
                key: ProviderAccountKey {
                    id,
                    epoch: uint(epoch)?,
                },
                provider: ProviderKind::parse(&p)?,
                billing: BillingKind::parse(&b)?,
                bound_ms: uint(bound)?,
                revoked_ms: revoked.map(uint).transpose()?,
            });
        }
        let next = if records.len() > limit as usize {
            let _ = records.pop();
            Some(records.last().ok_or(StoreError::Integrity)?.key.clone())
        } else {
            None
        };
        tx.commit().await?;
        Ok(ProviderAccountPage { records, next })
    }
    /// Latest epoch per account, filtered by provider *after* resolving the
    /// newest epoch across all providers. Revoked rows remain visible; no
    /// historical epoch can reappear as a current selectable candidate.
    /// The cursor is an account ID only because each ID appears once.
    pub async fn list_latest_provider_accounts(
        &self,
        uid: u32,
        provider: ProviderKind,
        after: Option<&str>,
        limit: u32,
    ) -> Result<ProviderAccountPage> {
        self.list_current_provider_accounts(uid, Some(provider), after, limit).await
    }
    /// Current principal-wide catalogue, with an optional provider filter.
    /// Historic epochs remain readable via list_provider_accounts only.
    pub async fn list_current_provider_accounts(
        &self,
        uid: u32,
        provider: Option<ProviderKind>,
        after: Option<&str>,
        limit: u32,
    ) -> Result<ProviderAccountPage> {
        self.list_current_provider_accounts_for(NativeOwner::Linux(uid),provider,after,limit).await
    }
    async fn list_current_provider_accounts_for(
        &self,
        access:NativeOwner<'_>,
        provider: Option<ProviderKind>,
        after: Option<&str>,
        limit: u32,
    )->Result<ProviderAccountPage>{
        if !(1..=64).contains(&limit) || after.is_some_and(|id| !valid_id(id)) {
            return Err(StoreError::ProviderTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = native_owner(&mut tx, access).await?;
        let rows:Vec<(String,i64,String,String,i64,Option<i64>)>=sqlx::query_as(
            "SELECT a.account_id,a.epoch,a.provider,a.billing_kind,a.bound_ms,a.revoked_ms FROM provider_account_epoch a WHERE a.owner_id=?1 AND a.account_id>?2 AND (?3 IS NULL OR a.provider=?3) AND a.epoch=(SELECT max(b.epoch) FROM provider_account_epoch b WHERE b.owner_id=a.owner_id AND b.account_id=a.account_id) ORDER BY a.account_id LIMIT ?4")
            .bind(&owner).bind(after.unwrap_or("")).bind(provider.map(|p| p.as_str())).bind(i64::from(limit)+1)
            .fetch_all(&mut *tx).await?;
        let mut records = Vec::new();
        for (id, epoch, p, b, bound, revoked) in rows {
            if !valid_id(&id)
                || epoch <= 0
                || revoked.is_some_and(|r| r < bound)
                || provider.is_some_and(|kind| kind.as_str() != p)
            {
                return Err(StoreError::Integrity);
            }
            records.push(ProviderAccountSummary {
                key: ProviderAccountKey {
                    id,
                    epoch: uint(epoch)?,
                },
                provider: ProviderKind::parse(&p)?,
                billing: BillingKind::parse(&b)?,
                bound_ms: uint(bound)?,
                revoked_ms: revoked.map(uint).transpose()?,
            });
        }
        let next = if records.len() > limit as usize {
            let _ = records.pop();
            Some(records.last().ok_or(StoreError::Integrity)?.key.clone())
        } else {
            None
        };
        tx.commit().await?;
        Ok(ProviderAccountPage { records, next })
    }
    pub async fn append_provider_capability(
        &self,
        uid: u32,
        k: &ProviderAccountKey,
        expected: u64,
        d: &CapabilityDraft,
        now: u64,
    ) -> Result<u64> {
        if !valid_key(k)
            || !valid_id(&d.adapter_version)
            || !valid_hash(&d.hash)
            || d.expires_ms.is_some_and(|e| e <= now)
        {
            return Err(StoreError::ProviderTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Global).await?;
        let epoch = int(k.epoch)?;
        let current_account: i64 = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM provider_account_epoch a WHERE a.owner_id=?1 AND a.account_id=?2 AND a.epoch=?3 AND a.revoked_ms IS NULL AND a.bound_ms<=?4 AND a.epoch=(SELECT max(b.epoch) FROM provider_account_epoch b WHERE b.owner_id=a.owner_id AND b.account_id=a.account_id))")
            .bind(&owner).bind(&k.id).bind(epoch).bind(int(now)?).fetch_one(&mut *tx).await?;
        if current_account != 1 {return Err(StoreError::ProviderTransition);}
        let current:i64=sqlx::query_scalar("SELECT coalesce(max(revision_no),0) FROM provider_capability_revision WHERE owner_id=? AND account_id=? AND epoch=?").bind(&owner).bind(&k.id).bind(epoch).fetch_one(&mut *tx).await?;
        let rev = next(current, expected)?;
        sqlx::query("INSERT INTO provider_capability_revision VALUES(?,?,?,?,?,?,?,?)")
            .bind(&owner)
            .bind(&k.id)
            .bind(epoch)
            .bind(rev)
            .bind(&d.adapter_version)
            .bind(d.hash.as_slice())
            .bind(int(now)?)
            .bind(d.expires_ms.map(int).transpose()?)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        uint(rev)
    }
    /// Principal-wide effects may target only the newest exact epoch, even
    /// if that epoch is already revoked. Historical receipts remain readable.
    pub async fn is_latest_provider_epoch(&self, uid: u32, k: &ProviderAccountKey) -> Result<bool> {
        if !valid_key(k) {
            return Err(StoreError::ProviderTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Global).await?;
        let latest: Option<i64> = sqlx::query_scalar(
            "SELECT max(epoch) FROM provider_account_epoch WHERE owner_id=? AND account_id=?",
        )
        .bind(&owner)
        .bind(&k.id)
        .fetch_one(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(latest == Some(int(k.epoch)?))
    }
    pub async fn current_provider_capability(
        &self,
        uid: u32,
        k: &ProviderAccountKey,
        now: u64,
    ) -> Result<Option<CapabilityRecord>> {
        if !valid_key(k) {
            return Err(StoreError::ProviderTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Global).await?;
        let row:Option<(i64,String,Vec<u8>,i64,Option<i64>)>=sqlx::query_as("SELECT c.revision_no,c.adapter_version,c.capability_hash,c.observed_ms,c.expires_ms FROM provider_capability_revision c JOIN provider_account_epoch a USING(owner_id,account_id,epoch) WHERE c.owner_id=?1 AND c.account_id=?2 AND c.epoch=?3 AND a.revoked_ms IS NULL AND c.observed_ms<=?4 AND (c.expires_ms IS NULL OR c.expires_ms>?4) AND c.revision_no=(SELECT max(p.revision_no) FROM provider_capability_revision p WHERE p.owner_id=c.owner_id AND p.account_id=c.account_id AND p.epoch=c.epoch)")
            .bind(&owner).bind(&k.id).bind(int(k.epoch)?).bind(int(now)?).fetch_optional(&mut *tx).await?;
        let result = row
            .map(|(r, v, h, o, e)| {
                Ok::<_, StoreError>(CapabilityRecord {
                    revision: uint(r)?,
                    adapter_version: v,
                    hash: decode_hash(h)?,
                    observed_ms: uint(o)?,
                    expires_ms: e.map(uint).transpose()?,
                })
            })
            .transpose()?;
        tx.commit().await?;
        Ok(result)
    }
    /// A new logical session for explicit account selection must not have
    /// any existing run or provider binding. This is metadata only.
    pub async fn unused_provider_session(&self, uid: u32, session: &SessionId) -> Result<bool> {
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Session(session.clone())).await?;
        let yes:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM conversation_session s JOIN conversation c USING(owner_id,conversation_id) WHERE s.owner_id=?1 AND s.session_id=?2 AND s.closed_ms IS NULL AND c.deleted_ms IS NULL AND NOT EXISTS(SELECT 1 FROM provider_session_binding p WHERE p.owner_id=s.owner_id AND p.session_id=s.session_id) AND NOT EXISTS(SELECT 1 FROM run_session r WHERE r.owner_id=s.owner_id AND r.session_id=s.session_id))")
            .bind(&owner).bind(session.as_str()).fetch_one(&mut *tx).await?;
        tx.commit().await?;
        Ok(yes == 1)
    }
    /// A binding is immutable; no automatic migration to another account.
    /// Exact retries of a still-current binding succeed without rewriting it.
    /// v22 denies API billing regardless of metadata.
    pub async fn bind_provider_session(
        &self,
        uid: u32,
        session: &SessionId,
        k: &ProviderAccountKey,
        capability: u64,
        thread: &str,
        now: u64,
    ) -> Result<()> {
        if !valid_key(k) || capability == 0 || !valid_id(thread) {
            return Err(StoreError::ProviderTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Session(session.clone())).await?;
        let saved = sqlx::query(include_str!("../queries/save_provider_session.sql"))
            .bind(&owner)
            .bind(session.as_str())
            .bind(&k.id)
            .bind(int(k.epoch)?)
            .bind(thread)
            .bind(int(capability)?)
            .bind(int(now)?)
            .execute(&mut *tx)
            .await?
            .rows_affected();
        if saved == 0 {
            use crate::{ProviderSessionState, provider_sessions::inspect_on};
            let record = inspect_on(&mut tx, uid, session, now)
                .await?
                .ok_or(StoreError::ProviderTransition)?;
            if record.state != ProviderSessionState::Saved
                || &record.binding.account != k
                || record.binding.capability_revision != capability
                || record.binding.thread_ref != thread
            {
                return Err(StoreError::ProviderTransition);
            }
        }
        tx.commit().await?;
        Ok(())
    }
    /// Publish the first acknowledged Codex native thread only against
    /// the exact first model run, live scope and reviewed capability.
    /// No generic binding retry: after an ambiguous commit the owner must
    /// reconcile its native thread and F01 record instead of reopening it.
    #[allow(clippy::too_many_arguments)]
    pub async fn bind_first_codex_session(
        &self,uid:u32,scope:&crate::BrowserSessionScope,run:&RunId,k:&ProviderAccountKey,
        capability:u64,capability_hash:[u8;32],thread:&str,expires_ms:u64,
        mut clock:impl FnMut()->u64,
    )->Result<()>{
        if !valid_key(k)||k.epoch!=1||capability==0||!valid_hash(&capability_hash)||!valid_id(thread){
            return Err(StoreError::ProviderTransition);
        }
        let mut tx=self.pool.begin().await?;
        let row:Option<(String,String,String,String)>=sqlx::query_as(include_str!("../queries/browser_session_scope.sql"))
            .bind(i64::from(uid)).bind(scope.session.as_str()).fetch_optional(&mut *tx).await?;
        let Some((owner,chat,workspace,project))=row else{return Err(StoreError::InvalidScope);};
        if owner!=scope.owner.as_str()||chat!=scope.conversation.as_str()||workspace!=scope.workspace.as_str()||project!=scope.project.as_str(){
            return Err(StoreError::InvalidScope);
        }
        let first:i64=sqlx::query_scalar(crate::run_sessions::FIRST_UNBOUND_MODEL_RUN_SQL)
            .bind(i64::from(uid)).bind(scope.session.as_str()).bind(run.as_str()).fetch_one(&mut *tx).await?;
        if first!=1{return Err(StoreError::ProviderTransition);}
        let now=crate::events::guarded_clock_in_tx(&mut tx,||Ok(clock())).await?;
        if now>=expires_ms{return Err(StoreError::ProviderTransition);}
        let current:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM provider_account_epoch a JOIN provider_capability_revision c USING(owner_id,account_id,epoch) WHERE a.owner_id=?1 AND a.account_id=?2 AND a.epoch=?3 AND a.provider='codex' AND a.billing_kind='subscription' AND a.credential_ref LIKE 'native-%' AND a.revoked_ms IS NULL AND a.bound_ms<=?4 AND a.epoch=(SELECT max(x.epoch) FROM provider_account_epoch x WHERE x.owner_id=a.owner_id AND x.account_id=a.account_id) AND c.revision_no=?5 AND c.capability_hash=?6 AND c.observed_ms<=?4 AND c.expires_ms>?4 AND c.revision_no=(SELECT max(y.revision_no) FROM provider_capability_revision y WHERE y.owner_id=c.owner_id AND y.account_id=c.account_id AND y.epoch=c.epoch))")
            .bind(&owner).bind(&k.id).bind(int(k.epoch)?).bind(int(now)?)
            .bind(int(capability)?).bind(capability_hash.as_slice()).fetch_one(&mut *tx).await?;
        if current!=1{return Err(StoreError::ProviderTransition);}
        let inserted=sqlx::query(include_str!("../queries/save_provider_session.sql"))
            .bind(&owner).bind(scope.session.as_str()).bind(&k.id).bind(int(k.epoch)?)
            .bind(thread).bind(int(capability)?).bind(int(now)?).execute(&mut *tx).await?.rows_affected();
        if inserted!=1{return Err(StoreError::ProviderTransition);}
        let after=crate::events::guarded_clock_in_tx(&mut tx,||Ok(clock())).await?;
        if after<now||after>=expires_ms{return Err(StoreError::ProviderTransition);}
        let saved=crate::provider_sessions::inspect_on(&mut tx,uid,&scope.session,after).await?
            .ok_or(StoreError::ProviderTransition)?;
        if saved.state!=crate::ProviderSessionState::Saved||saved.provider!=ProviderKind::Codex
            ||&saved.binding.account!=k||saved.binding.capability_revision!=capability||saved.binding.thread_ref!=thread{
            return Err(StoreError::ProviderTransition);
        }
        tx.commit().await?;
        Ok(())
    }
    /// Require exact expected account epoch and latest capability observation.
    /// No provider request is made by this declaration.
    pub async fn bind_provider_turn(
        &self,
        uid: u32,
        session: &SessionId,
        run: &RunId,
        k: &ProviderAccountKey,
        capability: u64,
        turn: &str,
        now: u64,
    ) -> Result<()> {
        if !valid_key(k) || capability == 0 || !valid_id(turn) {
            return Err(StoreError::ProviderTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Session(session.clone())).await?;
        let n=sqlx::query("INSERT INTO provider_turn_binding(owner_id,run_id,session_id,turn_ref,created_ms,capability_revision) SELECT p.owner_id,?1,p.session_id,?2,?3,?8 FROM provider_session_binding p WHERE p.owner_id=?4 AND p.session_id=?5 AND p.account_id=?6 AND p.epoch=?7 AND p.capability_revision=?8 AND ?8=(SELECT max(c.revision_no) FROM provider_capability_revision c WHERE c.owner_id=p.owner_id AND c.account_id=p.account_id AND c.epoch=p.epoch)")
            .bind(run.as_str()).bind(turn).bind(int(now)?).bind(&owner).bind(session.as_str()).bind(&k.id).bind(int(k.epoch)?).bind(int(capability)?).execute(&mut *tx).await?.rows_affected();
        if n != 1 {
            return Err(StoreError::ProviderTransition);
        }
        tx.commit().await?;
        Ok(())
    }
    /// Verify the immutable turn receipt without exposing provider IDs.
    /// Exact match only, with the original session and owner.
    pub async fn matches_provider_turn(
        &self,
        uid: u32,
        session: &SessionId,
        run: &RunId,
        k: &ProviderAccountKey,
        capability: u64,
        turn: &str,
    ) -> Result<bool> {
        if !valid_key(k) || capability == 0 || !valid_id(turn) {
            return Err(StoreError::ProviderTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Session(session.clone())).await?;
        let yes:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM provider_turn_binding t JOIN provider_session_binding s USING(owner_id,session_id) WHERE t.owner_id=? AND t.session_id=? AND t.run_id=? AND t.turn_ref=? AND s.account_id=? AND s.epoch=? AND t.capability_revision=?)")
            .bind(&owner).bind(session.as_str()).bind(run.as_str()).bind(turn).bind(&k.id).bind(int(k.epoch)?).bind(int(capability)?).fetch_one(&mut *tx).await?;
        tx.commit().await?;
        Ok(yes == 1)
    }
    /// Historical binding metadata; not proof of a currently connected session.
    pub async fn read_provider_binding(
        &self,
        uid: u32,
        session: &SessionId,
    ) -> Result<Option<ProviderBinding>> {
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Session(session.clone())).await?;
        let row:Option<(String,i64,i64,String,i64)>=sqlx::query_as("SELECT account_id,epoch,capability_revision,thread_ref,created_ms FROM provider_session_binding WHERE owner_id=? AND session_id=?").bind(&owner).bind(session.as_str()).fetch_optional(&mut *tx).await?;
        let result = row
            .map(|(id, e, r, t, at)| {
                Ok::<_, StoreError>(ProviderBinding {
                    account: ProviderAccountKey {
                        id,
                        epoch: uint(e)?,
                    },
                    capability_revision: uint(r)?,
                    thread_ref: t,
                    created_ms: uint(at)?,
                })
            })
            .transpose()?;
        tx.commit().await?;
        Ok(result)
    }
    /// Atomic, bounded set of distinct metrics from one observation.
    /// Exact receipt replay returns the original last sequence, even if later
    /// observations were appended. Changed or partial receipts never append.
    pub async fn append_provider_usage_batch(
        &mut self,
        uid: u32,
        session: &SessionId,
        run: &RunId,
        expected: u64,
        drafts: &[UsageDraft],
        now: u64,
    ) -> Result<u64> {
        if drafts.is_empty()
            || drafts.len() > 5
            || drafts.iter().enumerate().any(|(i, d)| {
                !valid_id(&d.evidence_ref) || drafts[..i].iter().any(|p| p.metric == d.metric)
            })
        {
            return Err(StoreError::ProviderTransition);
        }
        let end = expected
            .checked_add(drafts.len() as u64)
            .ok_or(StoreError::IntegerRange)?;
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Session(session.clone())).await?;
        let exists:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM provider_turn_binding WHERE owner_id=? AND session_id=? AND run_id=?)")
            .bind(&owner).bind(session.as_str()).bind(run.as_str()).fetch_one(&mut *tx).await?;
        if exists != 1 {
            return Err(StoreError::ProviderTransition);
        }
        let current: i64 = sqlx::query_scalar(
            "SELECT coalesce(max(seq),0) FROM provider_usage_receipt WHERE owner_id=? AND run_id=?",
        )
        .bind(&owner)
        .bind(run.as_str())
        .fetch_one(&mut *tx)
        .await?;
        if current != int(expected)? {
            if current < int(end)? {
                return Err(StoreError::ProviderTransition);
            }
            let rows:Vec<(String,Option<i64>,String,String,i64)>=sqlx::query_as(
                "SELECT metric,value,observation,evidence_ref,recorded_ms FROM provider_usage_receipt WHERE owner_id=? AND run_id=? AND seq>? AND seq<=? ORDER BY seq")
                .bind(&owner).bind(run.as_str()).bind(int(expected)?).bind(int(end)?).fetch_all(&mut *tx).await?;
            if rows.len() != drafts.len() {
                return Err(StoreError::ProviderTransition);
            }
            for (row, d) in rows.iter().zip(drafts) {
                let (kind, value) = d.observation.parts()?;
                if row.0 != d.metric.as_str()
                    || row.1 != value
                    || row.2 != kind
                    || row.3 != d.evidence_ref
                    || row.4 != int(now)?
                {
                    return Err(StoreError::ProviderTransition);
                }
            }
        } else {
            for (i, d) in drafts.iter().enumerate() {
                let seen:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM provider_usage_receipt WHERE owner_id=? AND run_id=? AND metric=? AND evidence_ref=?)")
                    .bind(&owner).bind(run.as_str()).bind(d.metric.as_str()).bind(&d.evidence_ref).fetch_one(&mut *tx).await?;
                if seen != 0 {
                    return Err(StoreError::ProviderTransition);
                }
                let (kind, value) = d.observation.parts()?;
                sqlx::query("INSERT INTO provider_usage_receipt VALUES(?,?,?,?,?,?,?,?)")
                    .bind(&owner)
                    .bind(run.as_str())
                    .bind(int(expected + i as u64 + 1)?)
                    .bind(d.metric.as_str())
                    .bind(value)
                    .bind(kind)
                    .bind(&d.evidence_ref)
                    .bind(int(now)?)
                    .execute(&mut *tx)
                    .await?;
            }
        }
        tx.commit().await?;
        Ok(end)
    }
    /// Observations remain distinct; no cost calculation or summing repeated
    /// counters. Historical usage may arrive after revocation, with evidence.
    pub async fn append_provider_usage(
        &mut self,
        uid: u32,
        session: &SessionId,
        run: &RunId,
        expected: u64,
        d: &UsageDraft,
        now: u64,
    ) -> Result<u64> {
        if !valid_id(&d.evidence_ref) {
            return Err(StoreError::ProviderTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Session(session.clone())).await?;
        let exists:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM provider_turn_binding WHERE owner_id=? AND session_id=? AND run_id=?)").bind(&owner).bind(session.as_str()).bind(run.as_str()).fetch_one(&mut *tx).await?;
        if exists != 1 {
            return Err(StoreError::ProviderTransition);
        }
        let current: i64 = sqlx::query_scalar(
            "SELECT coalesce(max(seq),0) FROM provider_usage_receipt WHERE owner_id=? AND run_id=?",
        )
        .bind(&owner)
        .bind(run.as_str())
        .fetch_one(&mut *tx)
        .await?;
        let seq = next(current, expected)?;
        let (kind, value) = d.observation.parts()?;
        sqlx::query("INSERT INTO provider_usage_receipt VALUES(?,?,?,?,?,?,?,?)")
            .bind(&owner)
            .bind(run.as_str())
            .bind(seq)
            .bind(d.metric.as_str())
            .bind(value)
            .bind(kind)
            .bind(&d.evidence_ref)
            .bind(int(now)?)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        uint(seq)
    }
    pub async fn list_provider_usage(
        &self,
        uid: u32,
        session: &SessionId,
        run: &RunId,
        after: u64,
        limit: u32,
    ) -> Result<UsagePage> {
        if !(1..=64).contains(&limit) {
            return Err(StoreError::ProviderTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Session(session.clone())).await?;
        let exists:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM provider_turn_binding WHERE owner_id=? AND session_id=? AND run_id=?)").bind(&owner).bind(session.as_str()).bind(run.as_str()).fetch_one(&mut *tx).await?;
        if exists != 1 {
            return Err(StoreError::ProviderTransition);
        }
        let rows:Vec<(i64,String,Option<i64>,String,i64)>=sqlx::query_as("SELECT seq,metric,value,observation,recorded_ms FROM provider_usage_receipt WHERE owner_id=? AND run_id=? AND seq>? ORDER BY seq LIMIT ?")
            .bind(&owner).bind(run.as_str()).bind(int(after)?).bind(i64::from(limit)+1).fetch_all(&mut *tx).await?;
        let mut records = Vec::new();
        let mut prior = after;
        for (seq, m, v, o, at) in rows {
            let seq = uint(seq)?;
            if prior.checked_add(1) != Some(seq) {
                return Err(StoreError::Integrity);
            }
            prior = seq;
            records.push(UsageRecord {
                sequence: seq,
                metric: UsageMetric::parse(&m)?,
                observation: TokenObservation::parse(&o, v)?,
                recorded_ms: uint(at)?,
            });
        }
        let next = if records.len() > limit as usize {
            let _ = records.pop();
            Some(records.last().ok_or(StoreError::Integrity)?.sequence)
        } else {
            None
        };
        tx.commit().await?;
        Ok(UsagePage { records, next })
    }
}

#[cfg(all(windows,feature="credential-windows"))]
impl Instance {
    /// Trusted native host only; the supplied proof must originate from
    /// independent F14 Authority, not a wire request or CLI report.
    pub async fn record_windows_native_account(&self,id:&str,expected_epoch:u64,proof:[u8;32],now:u64)->Result<ProviderAccountKey>{
        use ai_provider_gateway::claude::manual::native::catalog::windows::{principal::Principal,verify_product_store};
        let p=Principal::current().map_err(|_|StoreError::OwnerBinding)?;
        verify_product_store(&p,self.instance_directory()).map_err(|_|StoreError::UnsafePath)?;
        let result=self.record_native_provider_account_for(NativeOwner::Windows(&p),id,ProviderKind::Claude,expected_epoch,proof,now).await?;
        verify_product_store(&p,self.instance_directory()).map_err(|_|StoreError::UnsafePath)?;
        Ok(result)
    }
    pub async fn match_windows_native_account(&self,key:&ProviderAccountKey,proof:[u8;32])->Result<Option<ProviderAccountSummary>>{
        use ai_provider_gateway::claude::manual::native::catalog::windows::{principal::Principal,verify_product_store};
        let p=Principal::current().map_err(|_|StoreError::OwnerBinding)?;
        verify_product_store(&p,self.instance_directory()).map_err(|_|StoreError::UnsafePath)?;
        let row=self.match_native_provider_account_for(NativeOwner::Windows(&p),key,ProviderKind::Claude,proof).await?;
        verify_product_store(&p,self.instance_directory()).map_err(|_|StoreError::UnsafePath)?;
        Ok(row)
    }
    pub async fn list_windows_native_accounts(&self,after:Option<&str>,limit:u32)->Result<ProviderAccountPage>{
        use ai_provider_gateway::claude::manual::native::catalog::windows::{principal::Principal,verify_product_store};
        let p=Principal::current().map_err(|_|StoreError::OwnerBinding)?;
        verify_product_store(&p,self.instance_directory()).map_err(|_|StoreError::UnsafePath)?;
        let page=self.list_current_provider_accounts_for(NativeOwner::Windows(&p),Some(ProviderKind::Claude),after,limit).await?;
        verify_product_store(&p,self.instance_directory()).map_err(|_|StoreError::UnsafePath)?;
        Ok(page)
    }
}

#[cfg(all(windows,feature="credential-windows"))]
impl Instance {
    pub async fn windows_provider_account(&self,key:&ProviderAccountKey)->Result<Option<ProviderAccountSummary>>{
        use ai_provider_gateway::claude::manual::native::catalog::windows::{principal::Principal,verify_product_store};
        let p=Principal::current().map_err(|_|StoreError::OwnerBinding)?;
        verify_product_store(&p,self.instance_directory()).map_err(|_|StoreError::UnsafePath)?;
        let result=self.provider_account_for(NativeOwner::Windows(&p),key).await?;
        verify_product_store(&p,self.instance_directory()).map_err(|_|StoreError::UnsafePath)?;
        Ok(result)
    }
    pub async fn windows_provider_accounts(&self,after:Option<&ProviderAccountKey>,limit:u32)->Result<ProviderAccountPage>{
        use ai_provider_gateway::claude::manual::native::catalog::windows::{principal::Principal,verify_product_store};
        let p=Principal::current().map_err(|_|StoreError::OwnerBinding)?;
        verify_product_store(&p,self.instance_directory()).map_err(|_|StoreError::UnsafePath)?;
        let result=self.list_provider_accounts_for(NativeOwner::Windows(&p),after,limit).await?;
        verify_product_store(&p,self.instance_directory()).map_err(|_|StoreError::UnsafePath)?;
        Ok(result)
    }
}

#[cfg(all(windows,feature="credential-windows"))]
impl Instance {
    /// Exact latest account lookup, including revoked history. No cursor
    /// enumeration or inference of absence from a truncated page.
    pub async fn windows_latest_account(&self,id:&str)->Result<Option<ProviderAccountSummary>>{
        use ai_provider_gateway::claude::manual::native::catalog::windows::{principal::Principal,verify_product_store};
        if !valid_id(id){return Err(StoreError::ProviderTransition);}
        let p=Principal::current().map_err(|_|StoreError::OwnerBinding)?;
        verify_product_store(&p,self.instance_directory()).map_err(|_|StoreError::UnsafePath)?;
        let mut tx=self.pool.begin().await?;
        let owner=native_owner(&mut tx,NativeOwner::Windows(&p)).await?;
        let epoch:Option<i64>=sqlx::query_scalar("SELECT max(epoch) FROM provider_account_epoch WHERE owner_id=? AND account_id=?")
            .bind(&owner).bind(id).fetch_one(&mut *tx).await?;
        tx.commit().await?;
        let result=if let Some(epoch)=epoch{
            Some(self.provider_account_for(NativeOwner::Windows(&p),&ProviderAccountKey{id:id.to_owned(),epoch:uint(epoch)?}).await?.ok_or(StoreError::Integrity)?)
        }else{None};
        verify_product_store(&p,self.instance_directory()).map_err(|_|StoreError::UnsafePath)?;
        Ok(result)
    }
}
