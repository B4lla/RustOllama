//! Durable local registry of non-secret native OAuth receipts. This is a
//! metadata readback, not a second vault, independent identity verifier,
//! rollback witness or dispatch authority. Every product publication must
//! match an anchored native journal receipt and a fresh independent review.
use crate::provider_auth_launcher::RegistrationAuthority;
use ai_domain::{EvidenceId, OwnerId};
use ai_persistence::{Instance, NATIVE_REGISTRY_DIR, ProviderAccountKey};
use ai_provider_gateway::{
    AccountId, AccountKey, Scope,
    codex::{
        checkpoint::Anchor,
        profile_journal::{ActivationReview, AnchorStore, Journal, SelectionReview, View},
        wire_v2::{self, auth},
    },
    lifecycle::process::{
        self,
        onboarding::{Exit, Host, Prepared, Registration},
    },
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, DirBuilder, File, OpenOptions},
    io::{Read, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::PathBuf,
};
const MAX_RECORD: u64 = 4096;
const MAX_AGE: u64 = 600_000;
type Result<T> = std::result::Result<T, process::Error>;
fn io<T>(r: std::io::Result<T>) -> Result<T> {
    r.map_err(|_| process::Error::Io)
}
fn hex(bytes: [u8; 32]) -> String {
    bytes
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<Vec<_>>()
        .join("")
}
fn hash(domain: &[u8], bytes: &[u8]) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(domain);
    h.update(bytes);
    h.finalize().into()
}
#[derive(Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Record {
    version: u32,
    owner: String,
    account: String,
    profile: [u8; 32],
    release: [u8; 32],
    schema: [u8; 32],
    policy: [u8; 32],
    identity: [u8; 32],
    fingerprint: [u8; 32],
    claim: String,
    identity_evidence: String,
    exit_evidence: String,
    verified_ms: u64,
}
impl Record {
    fn valid(&self) -> bool {
        self.version == 1
            && OwnerId::parse(&self.owner).is_ok()
            && AccountId::parse(&self.account).is_ok()
            && [
                self.profile,
                self.release,
                self.schema,
                self.policy,
                self.identity,
                self.fingerprint,
            ]
            .into_iter()
            .all(|d| d != [0; 32])
            && [&self.claim, &self.identity_evidence, &self.exit_evidence]
                .into_iter()
                .all(|e| EvidenceId::parse(e).is_ok())
            && self.claim != self.identity_evidence
            && self.claim != self.exit_evidence
            && self.identity_evidence != self.exit_evidence
    }
    fn bytes(&self) -> Result<Vec<u8>> {
        if !self.valid() {
            return Err(process::Error::Review);
        }
        let b = serde_json::to_vec(self).map_err(|_| process::Error::Review)?;
        if b.len() as u64 > MAX_RECORD {
            return Err(process::Error::Limit);
        }
        Ok(b)
    }
    fn evidence(&self) -> Result<EvidenceId> {
        EvidenceId::parse(&format!(
            "reg-{}",
            hex(hash(b"rustollama/native-registration/v1", &self.bytes()?))
        ))
        .map_err(|_| process::Error::Review)
    }
    fn account_matches(&self, key: &AccountKey) -> bool {
        key.provider.as_str() == "codex"
            && key.owner.as_str() == self.owner
            && key.account.as_str() == self.account
    }
}
/// Retains the exact existing F01 instance lease. Directory creation is
/// explicit and only for this account-registry metadata, never for a vault.
pub struct Registry<'a> {
    _db: &'a Instance,
    dir: PathBuf,
    uid: u32,
    owner: OwnerId,
}
impl<'a> Registry<'a> {
    async fn locate(db: &'a Instance, create: bool) -> Result<Self> {
        let uid = ai_ipc::linux::local_uid().map_err(|_| process::Error::Review)?;
        let owner = db
            .local_owner_id(uid)
            .await
            .map_err(|_| process::Error::Review)?
            .ok_or(process::Error::Review)?;
        let parent = ai_ipc::linux::checked_directory(db.instance_directory())
            .map_err(|_| process::Error::Path)?;
        let path = parent.join(NATIVE_REGISTRY_DIR);
        if create {
            // No implicit replacement of an existing directory or symlink.
            io(DirBuilder::new().mode(0o700).create(&path))?;
            io(io(File::open(&parent))?.sync_all())?;
        }
        let dir = ai_ipc::linux::checked_directory(&path).map_err(|_| process::Error::Path)?;
        Ok(Self {
            _db: db,
            dir,
            uid,
            owner,
        })
    }
    pub async fn initialize(db: &'a Instance) -> Result<Self> {
        Self::locate(db, true).await
    }
    pub async fn open(db: &'a Instance) -> Result<Self> {
        Self::locate(db, false).await
    }
    fn path(&self, key: &AccountKey) -> Result<PathBuf> {
        if key.owner != self.owner || key.provider.as_str() != "codex" {
            return Err(process::Error::Review);
        }
        let dir = ai_ipc::linux::checked_directory(&self.dir).map_err(|_| process::Error::Path)?;
        // Typed account ID cannot escape the directory; hash names also
        // avoid disclosing account IDs in directory listings.
        let name = hex(hash(
            b"rustollama/native-registry/account/v1",
            key.account.as_str().as_bytes(),
        ));
        Ok(dir.join(format!("{name}.json")))
    }
    /// A new onboarding attempt may not reuse a durable registration slot,
    /// including an invalid or aliased file. Reopening never creates it.
    pub(super) fn ensure_fresh(&self, key: &AccountKey) -> Result<()> {
        match fs::symlink_metadata(self.path(key)?) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            _ => Err(process::Error::Review),
        }
    }
    fn check_file(&self, m: &fs::Metadata) -> Result<()> {
        if !m.is_file()
            || m.uid() != self.uid
            || m.mode() & 0o077 != 0
            || m.nlink() != 1
            || m.len() == 0
            || m.len() > MAX_RECORD
        {
            return Err(process::Error::Path);
        }
        Ok(())
    }
    fn read(&self, key: &AccountKey) -> Result<Record> {
        let path = self.path(key)?;
        let before = io(fs::symlink_metadata(&path))?;
        self.check_file(&before)?;
        let file = io(OpenOptions::new()
            .read(true)
            .custom_flags(rustix::fs::OFlags::NOFOLLOW.bits() as i32)
            .open(&path))?;
        let actual = io(file.metadata())?;
        self.check_file(&actual)?;
        if (before.dev(), before.ino(), before.len()) != (actual.dev(), actual.ino(), actual.len())
        {
            return Err(process::Error::Path);
        }
        let mut bytes = Vec::new();
        io((&file).take(MAX_RECORD + 1).read_to_end(&mut bytes))?;
        let after = io(fs::symlink_metadata(&path))?;
        self.check_file(&after)?;
        if (
            actual.dev(),
            actual.ino(),
            actual.len(),
            actual.mtime(),
            actual.mtime_nsec(),
        ) != (
            after.dev(),
            after.ino(),
            after.len(),
            after.mtime(),
            after.mtime_nsec(),
        ) || bytes.len() as u64 != actual.len()
        {
            return Err(process::Error::Path);
        }
        let record: Record = serde_json::from_slice(&bytes).map_err(|_| process::Error::Review)?;
        if !record.account_matches(key) || record.bytes()? != bytes {
            return Err(process::Error::Review);
        }
        Ok(record)
    }
    /// The actual non-clone gateway receipt is required, not serialized
    /// identity assertions. Create once; exact existing bytes are replayable.
    pub fn stage(&self, r: &Registration, now: u64) -> Result<EvidenceId> {
        let receipt = &r.receipt;
        let key = receipt.account();
        if now < receipt.verified_ms() || now - receipt.verified_ms() >= MAX_AGE {
            return Err(process::Error::Review);
        }
        let record = Record {
            version: 1,
            owner: key.owner.as_str().into(),
            account: key.account.as_str().into(),
            profile: receipt.profile_root(),
            release: receipt.release(),
            schema: receipt.schema(),
            policy: receipt.policy_revision(),
            identity: receipt.identity(),
            fingerprint: r.fingerprint,
            claim: r.claim.as_str().into(),
            identity_evidence: receipt.evidence().as_str().into(),
            exit_evidence: r.exit_evidence.as_str().into(),
            verified_ms: receipt.verified_ms(),
        };
        let bytes = record.bytes()?;
        let evidence = record.evidence()?;
        let path = self.path(key)?;
        match fs::symlink_metadata(&path) {
            Ok(_) => {
                if self.read(key)? != record {
                    return Err(process::Error::Review);
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let mut temp = io(tempfile::NamedTempFile::new_in(&self.dir))?;
                io(temp.write_all(&bytes))?;
                io(temp.as_file().sync_all())?;
                match temp.persist_noclobber(&path) {
                    Ok(file) => io(file.sync_all())?,
                    Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists => {
                        if self.read(key)? != record {
                            return Err(process::Error::Review);
                        }
                    }
                    Err(_) => return Err(process::Error::Io),
                }
            }
            Err(_) => return Err(process::Error::Io),
        }
        io(io(File::open(&self.dir))?.sync_all())?;
        if self.read(key)? != record {
            return Err(process::Error::Review);
        }
        Ok(evidence)
    }
    fn confirm(
        &self,
        prepared: &Prepared,
        claim: &EvidenceId,
        staged: &EvidenceId,
        now: u64,
    ) -> Result<()> {
        let r = prepared.review();
        let saved = self.read(&r.account)?;
        if saved.evidence()? != *staged
            || saved.claim != claim.as_str()
            || saved.fingerprint != prepared.fingerprint()
            || saved.profile != r.profile_root
            || saved.release != r.release
            || saved.schema != r.schema
            || saved.policy != r.policy_revision
            || r.expected_identity.is_some_and(|id| id != saved.identity)
            || saved.verified_ms > now
            || now >= r.expires_ms
        {
            return Err(process::Error::Review);
        }
        Ok(())
    }
    pub(super) fn validate_selection(&self, r: &SelectionReview, staged: &EvidenceId) -> Result<()> {
        let saved = self.read(&r.snapshot.key)?;
        if saved.evidence()? != *staged
            || r.generation != 1
            || saved.profile != r.profile
            || saved.release != r.release
            || saved.identity != r.identity
            || saved.policy != r.policy
        {
            return Err(process::Error::Review);
        }
        Ok(())
    }
    /// Read-only metadata correlation; never authorizes a native launch.
    pub(crate) fn verify_catalog_view(
        &self, key: &AccountKey, staged: &EvidenceId, view: &View,
    ) -> Result<()> {
        let saved = self.read(key)?;
        if saved.evidence()? != *staged
            || view.profile != saved.profile || view.release != saved.release
            || view.schema != saved.schema || view.policy != saved.policy
            || view.identity != Some(saved.identity) {
            return Err(process::Error::Review);
        }
        Ok(())
    }
    /// Verify the activated journal view against the same durable receipt,
    /// including the schema not carried by SelectionReview.
    pub(crate) fn verify_activated_selection(
        &self,
        r: &SelectionReview,
        staged: &EvidenceId,
        view: &View,
    ) -> Result<()> {
        self.validate_selection(r, staged)?;
        self.verify_catalog_view(&r.snapshot.key, staged, view)?;
        if view.status != ai_provider_gateway::codex::profile_journal::Status::Ready
            || view.held || view.generation != r.generation
        {
            return Err(process::Error::Review);
        }
        Ok(())
    }
    /// Verify current selection against the durable native registration,
    /// its published journal anchor and the exact latest F01 account epoch.
    /// No grant, launch, account change or implicit renewal is produced.
    pub async fn review_existing(
        &self,
        journal: &Journal,
        store: &mut impl AnchorStore,
        selection: &SelectionReview,
        epoch: &ProviderAccountKey,
        now: u64,
    ) -> Result<()> {
        let key = &selection.snapshot.key;
        let staged = journal.published_registration_receipt(store, key)
            .map_err(|_| process::Error::Review)?
            .ok_or(process::Error::Review)?;
        self.validate_selection(selection, &staged)?;
        let saved = self.read(key)?;
        let view = journal.view(key).map_err(|_| process::Error::Review)?
            .ok_or(process::Error::Review)?;
        if saved.schema != view.schema || saved.verified_ms > now {
            return Err(process::Error::Review);
        }
        crate::canonical_auth::review_codex_epoch(
            self._db, journal, store, selection, epoch, now,
        ).await.map_err(|_| process::Error::Review)
    }

    /// Recover only a published RegistrationPending state. Never recover
    /// Uncertain, Enrolling or an unpublished anchor by guessing an outcome.
    /// Physical profile identity and absence of workers must be independently
    /// reviewed again; the persisted receipt alone cannot activate a slot.
    pub async fn recover_pending<B: ai_provider_gateway::credential_vault::OsStore>(
        &self,
        journal: &mut Journal,
        store: &mut impl AnchorStore,
        broker: &mut ai_provider_gateway::credential_broker::host::Service<B>,
        key: &AccountKey,
        source: &mut impl PendingRecoverySource,
        confirmed: bool,
        mut clock: impl FnMut() -> u64,
    ) -> Result<()> {
        if !confirmed {
            return Err(process::Error::Review);
        }
        let now = clock();
        crate::canonical_auth::check_native_broker(broker, key, now)
            .await
            .map_err(|_| process::Error::Review)?;
        let (view, claim, staged, anchor) = journal
            .pending_registration_review(store, key)
            .map_err(|_| process::Error::Review)?
            .ok_or(process::Error::Review)?;
        let saved = self.read(key)?;
        if saved.evidence()? != staged
            || saved.claim != claim.as_str()
            || view.generation != 1
            || view.profile != saved.profile
            || view.release != saved.release
            || view.schema != saved.schema
            || view.policy != saved.policy
            || view.identity != Some(saved.identity)
            || saved.verified_ms > now
        {
            return Err(process::Error::Review);
        }
        let review = source.review_pending(key, &view, &claim, &staged, anchor, clock())?;
        let after = clock();
        if after < now
            || review.account != *key
            || review.generation != view.generation
            || review.claim != claim
            || review.staged != staged
            || review.anchor != anchor
            || review.observed_ms < now
            || review.observed_ms > after
            || after >= review.expires_ms
        {
            return Err(process::Error::Review);
        }
        crate::canonical_auth::check_native_broker(broker, key, after)
            .await
            .map_err(|_| process::Error::Review)?;
        let final_now = clock();
        if final_now < after || final_now >= review.expires_ms {
            return Err(process::Error::Review);
        }
        journal
            .commit_activation(store, final_now, &review)
            .map_err(|_| process::Error::Review)?;
        Ok(())
    }
    /// Resume either a published pending registration or a Ready slot.
    /// A crash between the two commits is recoverable on the next explicit
    /// invocation. Selection is requested AFTER activation, never reused.
    pub async fn recover_account<
        B: ai_provider_gateway::credential_vault::OsStore,
        V: PendingRecoverySource + SelectionSource,
    >(
        &self,
        journal: &mut Journal,
        store: &mut impl AnchorStore,
        broker: &mut ai_provider_gateway::credential_broker::host::Service<B>,
        key: &AccountKey,
        scope: &Scope,
        source: &mut V,
        confirmed: bool,
        mut clock: impl FnMut() -> u64,
    ) -> Result<ProviderAccountKey> {
        if !confirmed {
            return Err(process::Error::Review);
        }
        crate::canonical_auth::scope(self._db, key, scope)
            .await
            .map_err(|_| process::Error::Review)?;
        journal
            .require_published(store)
            .map_err(|_| process::Error::Review)?;
        let view = journal
            .view(key)
            .map_err(|_| process::Error::Review)?
            .ok_or(process::Error::Review)?;
        match view.status {
            ai_provider_gateway::codex::profile_journal::Status::RegistrationPending => {
                self.recover_pending(journal, store, broker, key, source, true, &mut clock)
                    .await?;
            }
            ai_provider_gateway::codex::profile_journal::Status::Ready if !view.held => {}
            _ => return Err(process::Error::Review),
        }
        let before = clock();
        crate::canonical_auth::check_native_broker(broker, key, before)
            .await
            .map_err(|_| process::Error::Review)?;
        let review = source.review(key, scope, clock())?;
        let now = clock();
        if now < before
            || review.observed_ms < before
            || review.observed_ms > now
            || &review.snapshot.key != key
            || &review.scope != scope
        {
            return Err(process::Error::Review);
        }
        let key = self.recover_ready(journal, store, broker, &review, now).await?;
        let after = clock();
        if after < now || after >= review.expires_ms || after >= review.snapshot.valid_until_ms {
            return Err(process::Error::Review);
        }
        self.review_existing(journal, store, &review, &key, after).await?;
        let checked = clock();
        if checked < after || checked >= review.expires_ms || checked >= review.snapshot.valid_until_ms {
            return Err(process::Error::Review);
        }
        crate::canonical_auth::check_native_broker(broker, &review.snapshot.key, checked)
            .await.map_err(|_| process::Error::Review)?;
        let final_now = clock();
        if final_now < checked || final_now >= review.expires_ms || final_now >= review.snapshot.valid_until_ms {
            return Err(process::Error::Review);
        }
        Ok(key)
    }
    /// Crash after Ready and before F01 publication: no new OAuth launch.
    /// Requires fresh independent review and exact anchored stage readback.
    pub async fn recover_ready<B: ai_provider_gateway::credential_vault::OsStore>(
        &self,
        journal: &Journal,
        store: &mut impl AnchorStore,
        broker: &mut ai_provider_gateway::credential_broker::host::Service<B>,
        review: &SelectionReview,
        now: u64,
    ) -> Result<ProviderAccountKey> {
        crate::canonical_auth::check_native_broker(broker, &review.snapshot.key, now)
            .await
            .map_err(|_| process::Error::Review)?;
        let staged = journal
            .published_registration_receipt(store, &review.snapshot.key)
            .map_err(|_| process::Error::Review)?
            .ok_or(process::Error::Review)?;
        let view = journal
            .view(&review.snapshot.key)
            .map_err(|_| process::Error::Review)?
            .ok_or(process::Error::Review)?;
        self.verify_activated_selection(review, &staged, &view)?;
        let uid = crate::canonical_auth::scope(self._db, &review.snapshot.key, &review.scope)
            .await.map_err(|_| process::Error::Review)?;
        let first = ProviderAccountKey { id: review.snapshot.key.account.as_str().into(), epoch: 1 };
        // A previous publication may have committed before the response was
        // lost. Read back the exact live epoch rather than issuing it again.
        let key = if self._db.provider_account(uid, &first).await
            .map_err(|_| process::Error::Review)?.is_some()
        {
            first
        } else {
            crate::canonical_auth::register_codex(self._db, journal, store, review, 0, now)
                .await.map_err(|_| process::Error::Review)?
        };
        crate::canonical_auth::review_codex_epoch(self._db, journal, store, review, &key, now)
            .await.map_err(|_| process::Error::Review)?;
        crate::canonical_auth::check_native_broker(broker, &review.snapshot.key, now)
            .await.map_err(|_| process::Error::Review)?;
        Ok(key)
    }
}
/// Independent physical identity and entitlement observation remains mandatory.
/// Trusted physical recovery source, not a UI assertion. Must verify the
/// exact isolated profile, current authenticated identity and quiescence.
pub trait PendingRecoverySource {
    fn review_pending(
        &mut self,
        key: &AccountKey,
        view: &View,
        claim: &EvidenceId,
        staged: &EvidenceId,
        anchor: Anchor,
        now: u64,
    ) -> Result<ActivationReview>;
}
pub trait SelectionSource {
    fn review(&mut self, key: &AccountKey, scope: &Scope, now: u64) -> Result<SelectionReview>;
}
pub struct RegisteredAuthority<'r, 'a, V> {
    pub registry: &'r Registry<'a>,
    pub source: V,
}
impl<V: SelectionSource> RegistrationAuthority for RegisteredAuthority<'_, '_, V> {
    fn stage(&mut self, r: &Registration, now: u64) -> Result<EvidenceId> {
        self.registry.stage(r, now)
    }
    fn selection(
        &mut self,
        key: &AccountKey,
        scope: &Scope,
        staged: &EvidenceId,
        now: u64,
    ) -> Result<SelectionReview> {
        let r = self.source.review(key, scope, now)?;
        if &r.snapshot.key != key || &r.scope != scope {
            return Err(process::Error::Review);
        }
        self.registry.validate_selection(&r, staged)?;
        Ok(r)
    }
}
/// Wrap the independently authenticated native Host. Never make up the
/// native account verification, containment, exit or activation flags.
pub struct RegistryHost<'r, 'a, H> {
    pub registry: &'r Registry<'a>,
    pub inner: H,
}
impl<H: Host> auth::Host for RegistryHost<'_, '_, H> {
    fn revalidate(&mut self, r: &auth::Review, now: u64) -> bool {
        self.inner.revalidate(r, now)
    }
    fn verify_oauth_url(&mut self, url: &str, r: &auth::Review) -> bool {
        self.inner.verify_oauth_url(url, r)
    }
    fn open_browser(&mut self, url: &str) -> std::result::Result<(), auth::Error> {
        self.inner.open_browser(url)
    }
    fn verify_account(
        &mut self,
        r: &auth::Review,
        a: auth::AccountView<'_>,
    ) -> std::result::Result<auth::Verification, auth::Error> {
        self.inner.verify_account(r, a)
    }
}
impl<H: Host> Host for RegistryHost<'_, '_, H> {
    fn claim_launch(&mut self, p: &Prepared, now: u64) -> Result<EvidenceId> {
        self.registry.ensure_fresh(&p.review().account)?;
        self.inner.claim_launch(p, now)
    }
    fn check_claim(&mut self, p: &Prepared, c: &EvidenceId, now: u64) -> bool {
        self.inner.check_claim(p, c, now)
    }
    fn launch_uncertain(&mut self, p: &Prepared, c: &EvidenceId) {
        self.inner.launch_uncertain(p, c)
    }
    fn uncertainty_evidence(
        &mut self,
        p: &Prepared,
        c: &EvidenceId,
        now: u64,
    ) -> Result<EvidenceId> {
        self.inner.uncertainty_evidence(p, c, now)
    }
    fn verify_initialized(
        &mut self,
        p: &Prepared,
        r: &wire_v2::startup::InitializeResponse,
    ) -> bool {
        self.inner.verify_initialized(p, r)
    }
    fn verify_exit(
        &mut self,
        p: &Prepared,
        c: &EvidenceId,
        e: Exit,
        success: bool,
        now: u64,
    ) -> Result<EvidenceId> {
        self.inner.verify_exit(p, c, e, success, now)
    }
    fn confirm_registration(
        &mut self,
        p: &Prepared,
        c: &EvidenceId,
        staged: &EvidenceId,
        anchor: Anchor,
        now: u64,
    ) -> Result<ai_provider_gateway::codex::profile_journal::ActivationReview> {
        self.registry.confirm(p, c, staged, now)?;
        self.inner.confirm_registration(p, c, staged, anchor, now)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn private_registry_reopens_exact_record_and_rejects_modified_or_aliased_bytes()
    -> Result<()> {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let root = io(tempfile::tempdir())?;
        io(fs::set_permissions(
            root.path(),
            fs::Permissions::from_mode(0o700),
        ))?;
        let mut db = Instance::initialize(root.path())
            .await
            .map_err(|_| process::Error::Review)?;
        let uid = ai_ipc::linux::local_uid().map_err(|_| process::Error::Review)?;
        let owner = OwnerId::parse("owner").map_err(|_| process::Error::Review)?;
        db.bind_local_owner(uid, &owner)
            .await
            .map_err(|_| process::Error::Review)?;
        let key = AccountKey {
            owner,
            provider: ai_provider_gateway::ProviderId::parse("codex")
                .map_err(|_| process::Error::Review)?,
            account: AccountId::parse("a").map_err(|_| process::Error::Review)?,
        };
        let registry = Registry::initialize(&db).await?;
        assert!(Registry::initialize(&db).await.is_err());
        assert!(registry.ensure_fresh(&key).is_ok());
        let path = registry.path(&key)?;
        let r = Record {
            version: 1,
            owner: "owner".into(),
            account: "a".into(),
            profile: [1; 32],
            release: [2; 32],
            schema: [3; 32],
            policy: [4; 32],
            identity: [5; 32],
            fingerprint: [6; 32],
            claim: "claim".into(),
            identity_evidence: "identity".into(),
            exit_evidence: "exit".into(),
            verified_ms: 1,
        };
        let bytes = r.bytes()?;
        // Synthetic metadata-only readback fixture; no real OAuth receipt.
        let mut f = io(OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&path))?;
        io(f.write_all(&bytes))?;
        io(f.sync_all())?;
        drop(f);
        drop(registry);
        let reopened = Registry::open(&db).await?;
        assert!(reopened.read(&key)? == r);
        assert!(reopened.ensure_fresh(&key).is_err());
        let mut changed = bytes.clone();
        changed.push(b' ');
        io(fs::write(&path, &changed))?;
        assert!(reopened.read(&key).is_err());
        io(fs::write(&path, &bytes))?;
        let alias = root.path().join("alias");
        io(fs::hard_link(&path, &alias))?;
        assert!(reopened.read(&key).is_err());
        io(fs::remove_file(&alias))?;
        io(fs::rename(&path, &alias))?;
        io(symlink(&alias, &path))?;
        assert!(reopened.read(&key).is_err());
        assert!(reopened.ensure_fresh(&key).is_err());
        io(fs::remove_file(&alias))?;
        assert!(reopened.ensure_fresh(&key).is_err());
        drop(reopened);
        db.close().await;
        Ok(())
    }
    #[test]
    fn receipt_digest_binds_every_identity_and_claim_field() -> Result<()> {
        let mut r = Record {
            version: 1,
            owner: "owner".into(),
            account: "a".into(),
            profile: [1; 32],
            release: [2; 32],
            schema: [3; 32],
            policy: [4; 32],
            identity: [5; 32],
            fingerprint: [6; 32],
            claim: "claim".into(),
            identity_evidence: "identity".into(),
            exit_evidence: "exit".into(),
            verified_ms: 1,
        };
        let original = r.evidence()?;
        r.fingerprint = [7; 32];
        assert_ne!(original, r.evidence()?);
        r.exit_evidence = r.claim.clone();
        assert!(r.evidence().is_err());
        Ok(())
    }
}
