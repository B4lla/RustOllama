//! F01-owned Codex startup. All state and the actual OS witness remain
//! under one authenticated principal's Instance lease. No direct IPC
//! construction, no automatic provisioning or enabling after restart.
use ai_domain::{CorrelationId, EvidenceId, OwnerId, Origin, RunEvent, RunEventInput, RunState, SessionId, Version};
use ai_persistence::{Instance, StoreError, ProviderPrincipal};
use ai_provider_gateway::{
    codex::{account_registry::{self, Registry, CleanupAuthority},
        checkpoint::{Anchor, RestoreReview}, profile_journal::{self, Journal, SelectionReview, ManualSwitchReview, RemovalReview},
        protected_anchor::ProtectedAnchor, wire_v2::{self, journal_host, startup as wire_startup}},
    AccountKey, Negotiated,
    credential_broker::{anchor::{Kind, Store}, host::{self, Clock, Service, codex_runner,
        codex_accounts::{self, AccountEntry, AccountPage, enrollment}},
        startup::{self, Configuration, Lease, LeasedStore, Started}},
    credential_vault::{BackendError, OsStore},
    lifecycle::{self, Pool, Limits, sessions::{Book, Segment},
        process::{admission, retirement, turn_driver, logout}},
};
use sha2::{Digest, Sha256};
use std::{fs, path::{Path, PathBuf}, sync::Arc};
use tokio::sync::Mutex;

#[cfg(target_os = "linux")]
use ai_provider_gateway::{codex::account_registry::{PrivateOwnerProtection, Platform},
    lifecycle::process::{cgroup, linux_enrollment}};
#[cfg(windows)]
use ai_provider_gateway::lifecycle::process::{job, windows_identity::{Principal, WindowsProtection}, windows_enrollment};
#[cfg(target_os = "linux")]
type ProfileProtection = PrivateOwnerProtection;
#[cfg(windows)]
type ProfileProtection = WindowsProtection;
type Profiles = Registry<ProfileProtection, ProtectedAnchor>;

/// Local identity remains owned by the runtime, never the UI.
struct LocalPrincipal {
    #[cfg(target_os = "linux")]
    uid:u32,
    #[cfg(windows)]
    windows:Principal,
    owner:OwnerId,
}
impl LocalPrincipal {
    fn verify(&self)->Result<(),Error>{
        #[cfg(target_os="linux")]
        if local_uid()?!=self.uid{return Err(Error::Principal);}
        #[cfg(windows)]
        {
            self.windows.revalidate().map_err(Error::Registry)?;
            if self.windows.owner().map_err(Error::Registry)?!=self.owner{return Err(Error::Principal);}
        }
        Ok(())
    }
    fn storage(&self)->ProviderPrincipal<'_>{
        #[cfg(target_os="linux")]
        {ProviderPrincipal::Linux(self.uid)}
        #[cfg(windows)]
        {ProviderPrincipal::Windows(&self.owner)}
    }
    fn protection(&self)->ProfileProtection{
        #[cfg(target_os="linux")]
        {PrivateOwnerProtection::new(self.uid)}
        #[cfg(windows)]
        {WindowsProtection::new(self.windows.clone())}
    }
    fn private_db(&self,path:&Path)->Result<(),Error>{
        #[cfg(target_os="linux")]
        {directory(path,self.uid)}
        #[cfg(windows)]
        {
            self.windows.private(path,true,true).map_err(Error::Registry)?;
            for name in ["state.sqlite3","state.sqlite3-wal","state.sqlite3-shm","state.sqlite3-journal","instance.lock"]{
                let target=path.join(name);
                match fs::symlink_metadata(&target){
                    Ok(_) => self.windows.private(&target,false,false).map_err(Error::Registry)?,
                    Err(e) if e.kind()==std::io::ErrorKind::NotFound=>{},
                    Err(_)=>return Err(Error::Path),
                }
            }
            Ok(())
        }
    }
    fn authority_root(&self,path:&Path,mode:Mode)->Result<(),Error>{
        #[cfg(target_os="linux")]
        {
            if mode==Mode::ProvisionConfirmed{
                use std::os::unix::fs::DirBuilderExt;
                let mut builder=fs::DirBuilder::new();builder.mode(0o700);
                builder.create(path).map_err(|_|Error::Path)?;
                sync_directory(path.parent().ok_or(Error::Path)?)?;
            }
            directory(path,self.uid)
        }
        #[cfg(windows)]
        {
            // Installer must prepare an empty explicitly protected directory.
            // No automated ACL modifications or inherited public permissions.
            self.windows.private(path,true,true).map_err(Error::Registry)?;
            if mode==Mode::ProvisionConfirmed && fs::read_dir(path).map_err(|_|Error::Path)?.next().is_some(){
                return Err(Error::RecoveryRequired);
            }
            Ok(())
        }
    }
}
#[derive(Debug)]
pub enum Error {
    Storage(StoreError), SchemaPending, Principal, Path, Entropy,
    Profile(profile_journal::Error), Registry(lifecycle::process::Error),
    Startup(startup::Error), Broker(host::Error), Lifecycle(lifecycle::Error),
    Sessions(lifecycle::Error), RecoveryRequired,
    Accounts(codex_accounts::Error), Driver(crate::codex_driver::Error),
    Intent(crate::codex_intent::Error),
    #[cfg(target_os="linux")]
    LinuxAccounts(crate::codex_accounts::Error),
}
impl From<StoreError> for Error { fn from(e: StoreError) -> Self { Self::Storage(e) } }
impl From<profile_journal::Error> for Error { fn from(e: profile_journal::Error) -> Self { Self::Profile(e) } }
impl From<startup::Error> for Error { fn from(e: startup::Error) -> Self { Self::Startup(e) } }
impl From<host::Error> for Error { fn from(e: host::Error) -> Self { Self::Broker(e) } }

/// Installation identity is provided by the independent provisioning
/// authority outside application backups. Not read from state.sqlite3.
pub struct Installation {
    pub owner: OwnerId,
    pub installation: [u8;32],
    pub witness: Arc<dyn Store>,
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode { ProvisionConfirmed, Reopen }
#[cfg(target_os="linux")]
fn local_uid() -> Result<u32, Error> {
    let (a, _b) = tokio::net::UnixStream::pair().map_err(|_| Error::Principal)?;
    Ok(a.peer_cred().map_err(|_| Error::Principal)?.uid())
}
fn id(installation: [u8;32], owner: &OwnerId, purpose: &[u8]) -> [u8;32] {
    let mut h = Sha256::new();
    h.update(b"rust-ai/codex-runtime/v1");
    h.update(installation);
    h.update((owner.as_str().len() as u64).to_le_bytes());
    h.update(owner.as_str().as_bytes());
    h.update(purpose);
    h.finalize().into()
}
#[cfg(target_os="linux")]
fn directory(path: &Path, uid: u32) -> Result<(), Error> {
    use std::os::unix::fs::MetadataExt;
    let m = fs::symlink_metadata(path).map_err(|_| Error::Path)?;
    if !path.is_absolute() || fs::canonicalize(path).map_err(|_| Error::Path)? != path
        || !m.is_dir() || m.uid() != uid || m.mode() & 0o077 != 0 { return Err(Error::Path); }
    Ok(())
}
#[cfg(target_os="linux")]
fn sync_directory(path: &Path) -> Result<(), Error> {
    fs::File::open(path).and_then(|f| f.sync_all()).map_err(|_| Error::Path)
}
fn fresh_epoch() -> Result<[u8;32], Error> {
    let mut epoch = [0;32];
    getrandom::fill(&mut epoch).map_err(|_| Error::Entropy)?;
    if epoch == [0;32] { return Err(Error::Entropy); }
    Ok(epoch)
}

/// Keeps the exclusive F01 Instance and dependent service alive in the
/// correct drop order; only borrows are provided to internal handlers.
pub struct Runtime<B> {
    service: Arc<Mutex<Service<LeasedStore<B>>>>,
    registry: Profiles,
    journal: Journal,
    profile_anchor: ProtectedAnchor,
    pool: Pool,
    book: Book,
    db: Instance,
    local: LocalPrincipal,
    owner: OwnerId,
    profile_path: PathBuf,
}
pub enum Opened<B> {
    Suspended(Runtime<B>),
    BrokerRecovery { session: ai_provider_gateway::credential_broker::recovery::Session<LeasedStore<B>>, db: Instance },
}
impl<B: OsStore> Runtime<B> {
    /// F01 migration 0044 is a dependency; deliberately do not create
    /// private shadow tables, infer a schema or repair a missing witness.
    #[cfg(target_os="linux")]
    pub async fn open(db: Instance, install: Installation, mode: Mode, limits: Limits,
        clock: &impl Clock, backend: impl FnOnce() -> Result<B, BackendError>) -> Result<Opened<B>, Error> {
        let local=LocalPrincipal{uid:local_uid()?,owner:install.owner.clone()};
        Self::open_local(db,install,local,mode,limits,clock,backend).await
    }
    async fn open_local(db: Instance, install: Installation, local:LocalPrincipal, mode: Mode, limits: Limits,
        clock: &impl Clock, backend: impl FnOnce() -> Result<B, BackendError>) -> Result<Opened<B>, Error> {
        local.verify()?;
        local.private_db(db.directory())?;
        if install.installation == [0;32] || local.owner!=install.owner
            || !db.provider_owner_matches(local.storage(), &install.owner).await? {
            return Err(Error::Principal);
        }
        if !db.provider_schema_ready().await? { return Err(Error::SchemaPending); }
        if mode == Mode::ProvisionConfirmed {
            // Reject any previous witness before making either local
            // profile file. Broker provisioning independently checks SQL.
            for kind in [Kind::Authority, Kind::Vault, Kind::CodexProfiles, Kind::CodexRegistry] {
                let key = ai_provider_gateway::credential_broker::anchor::Key::new(
                    install.installation, install.owner.clone(), kind).map_err(|_| Error::Principal)?;
                if install.witness.read(&key).map_err(|_| Error::RecoveryRequired)?.is_some() {
                    return Err(Error::RecoveryRequired);
                }
            }
        }
        let root = db.directory().join("codex-authority");
        let profile_path = root.join("profiles.journal");
        let registry_path = root.join("accounts.journal");
        let profile_id = id(install.installation, &install.owner, b"profile");
        let registry_id = id(install.installation, &install.owner, b"registry");
        let now = clock.now_ms()?;
        let epoch = fresh_epoch()?;
        let pool = Pool::new(epoch, limits, now).map_err(Error::Lifecycle)?;
        let book = Book::new(epoch, now).map_err(Error::Sessions)?;

        // Explicit new directory only. Partial provisioning is never
        // repeated by deleting it or deriving a witness from local files.
        let (journal, mut profile_anchor, registry) = match mode {
            Mode::ProvisionConfirmed => {
                local.authority_root(&root,mode)?;
                let journal = Journal::create(&profile_path, profile_id)?;
                journal.review_file(&profile_path, &mut local.protection())?;
                #[cfg(target_os="linux")]
                sync_directory(&root)?;
                let profile_anchor = ProtectedAnchor::provision(install.witness.clone(),
                    install.installation, install.owner.clone(), Kind::CodexProfiles, journal.anchor()?, true)?;
                let initial = account_registry::initial_anchor(&install.owner, registry_id).map_err(Error::Registry)?;
                let reg_anchor = ProtectedAnchor::provision(install.witness.clone(),
                    install.installation, install.owner.clone(), Kind::CodexRegistry, initial, true)?;
                let registry = Registry::create(&registry_path, install.owner.clone(), registry_id,
                    local.protection(), reg_anchor).map_err(Error::Registry)?;
                (journal, profile_anchor, registry)
            }
            Mode::Reopen => {
                local.authority_root(&root,mode)?;
                let profile_anchor = ProtectedAnchor::open(install.witness.clone(), install.installation,
                    install.owner.clone(), Kind::CodexProfiles)?;
                let reg_anchor = ProtectedAnchor::open(install.witness.clone(), install.installation,
                    install.owner.clone(), Kind::CodexRegistry)?;
                let journal = Journal::open(&profile_path, profile_id)?;
                journal.review_file(&profile_path, &mut local.protection())?;
                let registry = Registry::open(&registry_path, install.owner.clone(), registry_id,
                    local.protection(), reg_anchor).map_err(Error::Registry)?;
                (journal, profile_anchor, registry)
            }
        };
        journal.require_published(&mut profile_anchor)?;
        let (sql, guard) = db.provider_storage();
        let configuration = Configuration::new(sql, install.owner.clone(), install.installation,
            install.witness, Lease::retain_host_guard(guard))?;
        let started = match mode {
            Mode::ProvisionConfirmed => configuration.provision(clock, true, backend).await?,
            Mode::Reopen => configuration.reopen(clock, backend).await?,
        };
        match started {
            Started::Recovery(session) => Ok(Opened::BrokerRecovery { session, db }),
            Started::Suspended(service) => Ok(Opened::Suspended(Self {
                service: service.shared(), registry, journal, profile_anchor, pool, book,
                db, local, owner: install.owner, profile_path,
            })),
        }
    }

    /// Independent principal-owned startup review; incomplete registry
    /// claims and unverified previous child cleanup keep dispatch closed.
    pub async fn activate(&mut self, clock: &impl Clock, confirmed: bool,
        authority: &mut impl StartupAuthority) -> Result<(), Error> {
        if !confirmed {return Err(Error::Principal);}
        self.principal().await?;
        let anchor = self.journal.require_published(&mut self.profile_anchor)?;
        if !self.registry.startup_ready(&self.journal, &mut self.profile_anchor).map_err(Error::Registry)? {
            return Err(Error::RecoveryRequired);
        }
        let now = clock.now_ms()?;
        let evidence = authority.verify_no_old_workers(&self.owner, anchor, now)?;
        let after = clock.now_ms()?;
        if after < now || after.saturating_sub(now) > 10_000 || evidence.as_str().is_empty()
            || self.journal.require_published(&mut self.profile_anchor)? != anchor {
            return Err(Error::RecoveryRequired);
        }
        // F01 recovery updates interrupted runs only after physical absence
        // has been independently reviewed; queued prompts are never replayed.
        self.db.recover_provider_runs(self.local.storage(),&self.owner,after).await?;
        self.principal().await?;
        if self.journal.require_published(&mut self.profile_anchor)?!=anchor
            ||!self.registry.startup_ready(&self.journal,&mut self.profile_anchor).map_err(Error::Registry)?{
            return Err(Error::RecoveryRequired);
        }
        let final_now=clock.now_ms()?;
        if final_now<after||final_now.saturating_sub(now)>10_000{return Err(Error::RecoveryRequired);}
        self.service.lock().await.set_available(final_now, true, true).await?;
        Ok(())
    }
    pub async fn suspend(&mut self, clock: &impl Clock) -> Result<(), Error> {
        self.service.lock().await.set_available(clock.now_ms()?, false, true).await?;
        Ok(())
    }
    /// Real account service, authenticated against F01's owner on each use.
    pub async fn account_page(&mut self, after: Option<&ai_provider_gateway::AccountId>, limit: usize)
        -> Result<AccountPage, Error> {
        self.principal().await?;
        let mut broker=self.service.lock().await;
        let mut page=broker.codex_account_page(&self.journal,&mut self.profile_anchor,&self.owner,after,limit)
            .await.map_err(Error::Accounts)?;
        for entry in &mut page.entries{
            if entry.selectable{
                let key=AccountKey{owner:self.owner.clone(),
                    provider:ai_provider_gateway::ProviderId::parse("codex").map_err(|_|Error::Principal)?,
                    account:entry.account.clone()};
                entry.selectable=self.registry.review_ready(&self.journal,&mut self.profile_anchor,&key).map_err(Error::Registry)?;
            }
        }
        Ok(page)
    }
    async fn principal(&self) -> Result<(), Error> {
        self.local.verify()?;
        self.local.private_db(self.db.directory())?;
        if !self.db.provider_owner_matches(self.local.storage(),&self.owner).await?{
            return Err(Error::Principal);
        }
        self.journal.review_file(&self.profile_path,&mut self.local.protection())?;
        Ok(())
    }
    fn account(&self,key:&AccountKey)->Result<(),Error>{
        if key.owner!=self.owner||key.provider.as_str()!="codex"{return Err(Error::Principal);}
        Ok(())
    }

    /// Concrete Linux platform path; caller supplies only the trusted
    /// release/configuration policy and reviewed dedicated containment.
    #[cfg(target_os="linux")]
    pub async fn enroll_linux(&mut self, clock:&impl Clock, mut request:enrollment::Request,
        decoder:&wire_v2::Decoder, policy:linux_enrollment::Policy,
        cancel:&tokio::sync::watch::Receiver<bool>, progress:&tokio::sync::watch::Sender<enrollment::Progress>,
    )->Result<AccountEntry,Error> {
        self.principal().await?;
        if policy.account.owner!=self.owner {return Err(Error::Principal);}
        let witness=request.containment.witness().map_err(Error::Registry)?;
        let mut platform=linux_enrollment::LinuxEnrollment::new(&request.prepared,policy,witness)
            .map_err(Error::Registry)?;
        self.enroll(clock,request,decoder,&mut platform,cancel,progress).await
    }
    #[cfg(target_os="linux")]
    pub async fn enroll<H: Platform>(&mut self, clock: &impl Clock, request: enrollment::Request,
        decoder: &wire_v2::Decoder, platform: &mut H, cancel: &tokio::sync::watch::Receiver<bool>,
        progress: &tokio::sync::watch::Sender<enrollment::Progress>,
    ) -> Result<AccountEntry, Error> {
        self.principal().await?;
        let mut broker = self.service.lock().await;
        let mut accounts = crate::codex_accounts::Accounts::attach(&mut self.db, self.local.uid, self.owner.clone(),
            &mut *broker, &mut self.journal, &mut self.profile_anchor, &mut self.pool).await.map_err(Error::LinuxAccounts)?;
        accounts.enroll(clock, &mut self.registry, request, decoder, platform, cancel, progress)
            .await.map_err(Error::LinuxAccounts)
    }
    #[cfg(windows)]
    pub async fn enroll_windows(&mut self,clock:&impl Clock,request:enrollment::Request,
        decoder:&wire_v2::Decoder,policy:windows_enrollment::Policy,
        cancel:&tokio::sync::watch::Receiver<bool>,progress:&tokio::sync::watch::Sender<enrollment::Progress>,
    )->Result<AccountEntry,Error>{
        self.principal().await?;
        self.account(&request.prepared.review().account)?;
        self.service.lock().await.enroll_codex_windows(&mut self.registry,&mut self.journal,
            &mut self.profile_anchor,&mut self.pool,clock,request,decoder,self.local.windows.clone(),policy,cancel,progress)
            .await.map_err(Error::Accounts)
    }
    pub async fn switch(&mut self, clock: &impl Clock, review: &ManualSwitchReview,
        negotiated: &Negotiated) -> Result<Anchor, Error> {
        self.principal().await?;
        self.account(&review.target.snapshot.key)?;
        self.registry.review_selection(&self.journal,&mut self.profile_anchor,&review.target,clock.now_ms()?)
            .map_err(Error::Registry)?;
        self.service.lock().await.switch_codex_profile(&mut self.journal,&mut self.profile_anchor,
            &mut self.pool,&mut self.book,clock,review,negotiated).await.map_err(Error::Accounts)
    }
    pub async fn revoke_idle(&mut self, clock: &impl Clock, account: &AccountKey, generation: u64,
        confirmed: bool, evidence: &EvidenceId) -> Result<Anchor, Error> {
        self.principal().await?;
        self.account(account)?;
        self.service.lock().await.revoke_idle_codex_profile(&mut self.journal,&mut self.profile_anchor,
            &mut self.pool,clock,account,generation,confirmed,evidence).await.map_err(Error::Accounts)
    }
    #[cfg(target_os="linux")]
    pub async fn logout_linux(&mut self,clock:&impl Clock,prepared:logout::Prepared,
        decoder:&wire_v2::Decoder,policy:linux_enrollment::Policy,timeout:u64,mut group:cgroup::Group,
    )->Result<EvidenceId,Error> {
        self.principal().await?;
        if policy.account.owner!=self.owner {return Err(Error::Principal);}
        let witness=group.witness().map_err(Error::Registry)?;
        let mut platform=linux_enrollment::LinuxLogout::new(&prepared,policy,witness).map_err(Error::Registry)?;
        self.logout(clock,prepared,decoder,&mut platform,timeout,group).await
    }
    #[cfg(target_os="linux")]
    pub async fn logout(&mut self, clock: &impl Clock, prepared: logout::Prepared,
        decoder: &wire_v2::Decoder, platform: &mut impl logout::Host, timeout: u64,
        group: cgroup::Group) -> Result<EvidenceId, Error> {
        self.principal().await?;
        let mut broker = self.service.lock().await;
        let mut accounts = crate::codex_accounts::Accounts::attach(&mut self.db, self.local.uid, self.owner.clone(),
            &mut *broker, &mut self.journal, &mut self.profile_anchor, &mut self.pool).await.map_err(Error::LinuxAccounts)?;
        accounts.logout(clock, &mut self.registry, prepared, decoder, platform, timeout, group)
            .await.map_err(Error::LinuxAccounts)
    }
    #[cfg(windows)]
    pub async fn logout_windows(&mut self,clock:&impl Clock,prepared:logout::Prepared,
        decoder:&wire_v2::Decoder,policy:windows_enrollment::Policy,timeout:u64,group:job::Group,
    )->Result<EvidenceId,Error>{
        self.principal().await?;
        self.account(&prepared.review().account)?;
        self.service.lock().await.logout_codex_windows(&mut self.registry,&mut self.journal,
            &mut self.profile_anchor,&mut self.pool,clock,prepared,decoder,self.local.windows.clone(),policy,timeout,group)
            .await.map_err(Error::Accounts)
    }
    pub async fn recover_enrollment(&mut self, clock: &impl Clock, account: &AccountKey,
        confirmed: bool, evidence: &EvidenceId, authority: &mut impl CleanupAuthority) -> Result<(), Error> {
        self.principal().await?;
        self.account(account)?;
        self.service.lock().await.recover_codex_enrollment(&mut self.registry,&mut self.journal,
            &mut self.profile_anchor,&mut self.pool,clock,account,confirmed,evidence,authority).await.map_err(Error::Accounts)
    }
    pub async fn remove(&mut self, clock: &impl Clock, review: &RemovalReview) -> Result<Anchor, Error> {
        self.principal().await?;
        self.account(&review.account)?;
        self.service.lock().await.remove_codex_profile(&mut self.journal,&mut self.profile_anchor,
            &mut self.pool,clock,review).await.map_err(Error::Accounts)
    }

    /// New local chat/session and history are available on both platforms.
    /// No provider process is started by these storage operations.
    pub async fn create_chat(&mut self,chat:&ai_domain::ConversationId,session:&SessionId,
        project:Option<&ai_persistence::ProjectRef>,clock:&impl Clock)->Result<(),Error>{
        self.principal().await?;
        self.db.create_provider_chat(self.local.storage(),&self.owner,chat,session,project,clock.now_ms()?).await?;
        Ok(())
    }
    pub async fn read_messages(&self,chat:&ai_domain::ConversationId,after:u64,limit:u32)
        ->Result<Vec<ai_persistence::HistoryMessage>,Error>{
        self.principal().await?;
        Ok(self.db.read_provider_messages(self.local.storage(),&self.owner,chat,after,limit).await?)
    }
    pub async fn list_chats(&self,after:Option<&ai_domain::ConversationId>,limit:u32)
        ->Result<Vec<ai_persistence::ConversationSummary>,Error>{
        self.principal().await?;
        Ok(self.db.list_provider_chats(self.local.storage(),&self.owner,after,limit).await?)
    }

    /// Restore metadata for an already reviewed saved conversation.
    /// No worker, request or permission is restored from disk.
    pub async fn restore(&mut self, clock: &impl Clock, review: &RestoreReview,
        selection: &SelectionReview, segment: Segment, negotiated: &Negotiated) -> Result<(), Error> {
        self.principal().await?;
        if selection.scope.owner != self.owner || segment.thread.binding().selection().scope != selection.scope
            || segment.thread.binding().selection().account != selection.snapshot.key {
            return Err(Error::Principal);
        }
        let now = clock.now_ms()?;
        self.registry.review_selection(&self.journal, &mut self.profile_anchor, selection, now)
            .map_err(Error::Registry)?;
        // The F01 conversation must contain the actual prior terminal
        // publication, not just a provider checkpoint. Incomplete local
        // publication cannot silently restore a different history.
        if self.journal.require_published(&mut self.profile_anchor)?!=review.anchor{
            return Err(Error::RecoveryRequired);
        }
        let linked=self.db.provider_run_session(self.local.storage(),&self.owner,&review.last_run).await?
            .ok_or(Error::RecoveryRequired)?;
        let project_matches=match (&linked.project,&selection.scope.project){
            (None,None)=>true,
            (Some(p),Some(id))=>&p.project==id&&p.workspace==selection.scope.workspace,
            _=>false,
        };
        // A historical session can have been closed normally. Its prior
        // run must belong to this conversation/project; a new live session
        // is separately checked by resume_metadata and send.
        if linked.conversation!=selection.scope.conversation||!project_matches{
            return Err(Error::RecoveryRequired);
        }
        self.check_terminal_history(&review.last_run).await?;
        let checkpoint=self.journal.checkpoint_view(review.anchor,&selection.snapshot.key,segment.thread.id())?
            .ok_or(Error::RecoveryRequired)?;
        if let Some(expected)=checkpoint.local_transcript{
            let prior=self.db.provider_transcript(self.local.storage(),&self.owner,&selection.scope.conversation).await?;
            if wire_v2::history::transcript_commitment(&prior.fingerprints)!=expected{return Err(Error::RecoveryRequired);}
        }
        if self.journal.require_published(&mut self.profile_anchor)?!=review.anchor{
            return Err(Error::RecoveryRequired);
        }
        self.journal.restore_checkpoint(clock.now_ms()?, review, segment, &selection.snapshot, negotiated,
            &mut self.pool, &mut self.book)?;
        Ok(())
    }

    async fn check_terminal_history(&self,run:&ai_domain::RunId)->Result<(),Error>{
        let records=self.db.events_after(&self.owner,run,0,4).await?;
        if records.len()!=3
            || records[0].event.state()!=RunState::Queued
            || records[1].event.state()!=RunState::Preparing
            || !matches!(records[2].event.state(),RunState::Completed|RunState::Failed|RunState::Cancelled)
            || records.iter().any(|r|r.event.origin()!=Origin::ExternalProvider){
            return Err(Error::RecoveryRequired);
        }
        Ok(())
    }

    /// Resolve the exact private raw reference from the existing checkpoint
    /// after restoring logical metadata. This is a trusted host-only API,
    /// not an IPC response or authority to launch. The host still must
    /// independently review ownership/history and obtain a fresh grant.
    pub async fn resume_metadata(&mut self,session:&SessionId,selection:&SelectionReview,
        segment:&Segment,clock:&impl Clock)
        ->Result<(ai_provider_gateway::lifecycle::dispatch::NativeLink,String),Error>{
        self.principal().await?;
        if selection.scope.owner!=self.owner||segment.thread.binding().selection().scope!=selection.scope
            ||segment.thread.binding().selection().account!=selection.snapshot.key
            ||self.book.view(&selection.scope).is_none_or(|v|!v.current.same_checkpoint(segment)||v.awaiting_context||v.awaiting_checkpoint)
            ||!self.db.provider_chat_admissible(self.local.storage(),&self.owner,session,
                &selection.scope.conversation,&selection.scope.workspace,selection.scope.project.as_ref(),
                &selection.run).await?{
            return Err(Error::RecoveryRequired);
        }
        self.registry.review_selection(&self.journal,&mut self.profile_anchor,selection,clock.now_ms()?)
            .map_err(Error::Registry)?;
        let anchor=self.journal.require_published(&mut self.profile_anchor)?;
        let checkpoint=self.journal.checkpoint_view(anchor,&selection.snapshot.key,segment.thread.id())?
            .ok_or(Error::RecoveryRequired)?;
        let linked=self.db.provider_run_session(self.local.storage(),&self.owner,&checkpoint.last_run).await?
            .ok_or(Error::RecoveryRequired)?;
        if linked.conversation!=selection.scope.conversation{return Err(Error::RecoveryRequired);}
        self.check_terminal_history(&checkpoint.last_run).await?;
        if let Some(expected)=checkpoint.local_transcript{
            let prior=self.db.provider_transcript(self.local.storage(),&self.owner,&selection.scope.conversation).await?;
            if wire_v2::history::transcript_commitment(&prior.fingerprints)!=expected{return Err(Error::RecoveryRequired);}
        }
        self.service.lock().await.select_codex_profile(&self.journal,&mut self.profile_anchor,
            clock,selection).await.map_err(Error::Accounts)?;
        if self.journal.require_published(&mut self.profile_anchor)?!=anchor{return Err(Error::RecoveryRequired);}
        self.journal.projected_resume(anchor,segment)?.ok_or(Error::RecoveryRequired)
    }

    /// Resolve a current selection from the actual published local and
    /// central account registries. The external profile review is supplied
    /// by the authenticated host, not by an IPC caller/model.
    pub async fn prepare_selection(&mut self,session:&SessionId,segment:&Segment,run:ai_domain::RunId,
        review:crate::codex_intent::ProfileReview,clock:&impl Clock)
        ->Result<crate::codex_intent::Selection,Error>{
        self.principal().await?;
        let key=&review.snapshot.key;
        let scope=&review.snapshot.scope;
        self.account(key)?;
        if scope.owner!=self.owner||!self.db.provider_chat_admissible(self.local.storage(),&self.owner,session,
            &scope.conversation,&scope.workspace,scope.project.as_ref(),&run).await?{
            return Err(Error::Principal);
        }
        if !self.registry.review_ready(&self.journal,&mut self.profile_anchor,key).map_err(Error::Registry)?{
            return Err(Error::RecoveryRequired);
        }
        let view=self.journal.view(key)?.ok_or(Error::RecoveryRequired)?;
        let selection=crate::codex_intent::selection(review,&view,segment,run,clock.now_ms()?)
            .map_err(Error::Intent)?;
        self.registry.review_selection(&self.journal,&mut self.profile_anchor,&selection.selection,clock.now_ms()?)
            .map_err(Error::Registry)?;
        // Also check broker availability/revocation and exact native locator
        // now; construction itself neither issues a grant nor reserves a run.
        self.service.lock().await.select_codex_profile(&self.journal,&mut self.profile_anchor,
            clock,&selection.selection).await.map_err(Error::Accounts)?;
        Ok(selection)
    }

    /// Construct the exact broker request locally. The UI never chooses a
    /// credential locator, session digest, nonce, or serialized broker grant.
    /// Independently reviewed live evidence remains mandatory.
    pub async fn prepare_intent(&mut self,session:&SessionId,
        input:crate::codex_intent::Input,authority:&mut impl crate::codex_intent::Authority,
        clock:&impl Clock)->Result<codex_runner::Intent,Error>{
        self.principal().await?;
        let selection=&input.request.selection;
        if selection.scope.owner!=self.owner||selection.snapshot.key.owner!=self.owner
            ||!self.db.provider_chat_admissible(self.local.storage(),&self.owner,session,
                &selection.scope.conversation,&selection.scope.workspace,selection.scope.project.as_ref(),
                &selection.run).await? {return Err(Error::Principal);}
        let now=clock.now_ms()?;
        self.registry.review_selection(&self.journal,&mut self.profile_anchor,selection,now)
            .map_err(Error::Registry)?;
        let anchor=self.journal.require_published(&mut self.profile_anchor)?;
        let credential=self.service.lock().await.select_codex_profile(&self.journal,&mut self.profile_anchor,
            clock,selection).await.map_err(Error::Accounts)?;
        let intent=crate::codex_intent::build(input,credential,authority,clock)
            .await.map_err(Error::Intent)?;
        self.principal().await?;
        if self.journal.require_published(&mut self.profile_anchor)?!=anchor{
            return Err(Error::RecoveryRequired);
        }
        self.registry.review_selection(&self.journal,&mut self.profile_anchor,&intent.request.selection,clock.now_ms()?)
            .map_err(Error::Registry)?;
        Ok(intent)
    }

    /// A real foreground local chat turn on this exact Runtime. Only a
    /// trusted host may construct Intent; caller supplies independent OS
    /// supervision. Persist user input + queued event before dispatch.
    pub async fn send<A, H, O>(&mut self, session: &SessionId, correlation: CorrelationId,
        intent: codex_runner::Intent, authority: &mut A, driver: &mut H,
        startup_decoder: &mut wire_startup::Decoder, decoder: &mut wire_v2::Decoder,
        observer: &mut O, clock: &impl Clock, registration_evidence: EvidenceId,
    ) -> Result<codex_runner::Completed, Error>
    where A: admission::Authority + journal_host::Authority + retirement::RetainedExitAuthority,
        H: turn_driver::Host, O: codex_runner::Observer,
    {
        self.principal().await?;
        let selection = &intent.request.selection;
        if !intent.confirmed || !intent.request.capture_response || selection.scope.owner != self.owner
            || selection.snapshot.key.owner != self.owner
            || intent.request.segment.thread.binding().selection().scope != selection.scope {
            return Err(Error::Principal);
        }
        intent.validate().map_err(|e|Error::Driver(crate::codex_driver::Error::Driver(e)))?;
        if !self.db.provider_chat_admissible(self.local.storage(),&self.owner,session,
            &selection.scope.conversation,&selection.scope.workspace,selection.scope.project.as_ref(),
            &selection.run).await? {return Err(Error::Principal);}
        let now = clock.now_ms()?;
        self.registry.review_selection(&self.journal, &mut self.profile_anchor, selection, now)
            .map_err(Error::Registry)?;
        if !self.service.lock().await.available() { return Err(Error::RecoveryRequired); }
        let anchor=self.journal.require_published(&mut self.profile_anchor)?;
        let checkpoint=self.journal.checkpoint_view(anchor,&selection.snapshot.key,intent.request.segment.thread.id())?;
        if let Some(saved)=&checkpoint{
            let link=intent.request.existing_link.as_ref().ok_or(Error::RecoveryRequired)?;
            if intent.request.resume.is_none()||link.mapping.native!=saved.native
                ||link.mapping.checkpoint!=saved.checkpoint||link.mapping.profile!=saved.profile
                ||link.mapping.identity!=saved.identity||link.mapping.history!=saved.history{
                return Err(Error::RecoveryRequired);
            }
            let linked=self.db.provider_run_session(self.local.storage(),&self.owner,&saved.last_run).await?
                .ok_or(Error::RecoveryRequired)?;
            if linked.conversation!=selection.scope.conversation{return Err(Error::RecoveryRequired);}
            self.check_terminal_history(&saved.last_run).await?;
        }else if intent.request.resume.is_some()||intent.request.existing_link.is_some(){
            return Err(Error::RecoveryRequired);
        }
        // A projected ordinary conversation cannot silently acquire a
        // fresh native thread while local history already exists.
        // Read under the F01 principal and recheck all bytes atomically
        // when committing the next queued prompt.
        let prior=if matches!(intent.request.segment.thread.origin(),ai_provider_gateway::ThreadOrigin::New){
            let value=self.db.provider_transcript(self.local.storage(),&self.owner,&selection.scope.conversation).await?;
            if let Some(expected)=checkpoint.as_ref().and_then(|c|c.local_transcript){
                if wire_v2::history::transcript_commitment(&value.fingerprints)!=expected{return Err(Error::RecoveryRequired);}
            }
            match &intent.request.existing_link{
                Some(link) if link.protocol.as_str().starts_with("ct-")=>{
                    if value.fingerprints.is_empty()
                        ||driver.prior_transcript()!=Some(value.fingerprints.as_slice()){
                        return Err(Error::RecoveryRequired);
                    }
                }
                None if !value.fingerprints.is_empty()=>return Err(Error::RecoveryRequired),
                _=>{}
            }
            Some(value)
        }else{None};
        let staged=match self.book.view(&selection.scope) {
            Some(view) if !view.awaiting_context && !view.awaiting_checkpoint
                && (view.current==intent.request.segment
                    ||(checkpoint.is_some()&&view.current.same_checkpoint(&intent.request.segment))) => None,
            Some(_) => return Err(Error::RecoveryRequired),
            None => {
                if checkpoint.is_some(){return Err(Error::RecoveryRequired);}
                Some(self.book.stage_registration(&mut self.pool,now,intent.request.segment.clone(),registration_evidence)
                    .map_err(Error::Lifecycle)?)
            }
        };
        if self.journal.require_published(&mut self.profile_anchor)?!=anchor{return Err(Error::RecoveryRequired);}
        let queued = RunEvent::new(RunEventInput { run: selection.run.clone(), owner: self.owner.clone(),
            correlation, version: Version::V1, sequence: 1, created_ms: now, timestamp_ms: now,
            origin: Origin::ExternalProvider, state: RunState::Queued }).map_err(|_| Error::Principal)?;
        if let Some(prior)=&prior{
            self.db.append_provider_start_checked(self.local.storage(),session,&selection.scope.conversation,&queued,&intent.text,prior).await?;
        }else{
            self.db.append_provider_start_for(self.local.storage(), session, &selection.scope.conversation, &queued, &intent.text).await?;
        }
        if let Some(candidate)=staged{self.book=candidate;}
        crate::codex_driver::execute(&mut self.db, self.local.storage(), session, &mut self.registry,
            self.service.clone(), intent, &mut self.pool, &mut self.book, &mut self.journal,
            &mut self.profile_anchor, authority, driver, startup_decoder, decoder, observer, clock)
            .await.map_err(Error::Driver)
    }

    /// Concrete local foreground route for a fixed independently reviewed
    /// authorization. No host observer implementation is required from
    /// the UI. The trusted IPC/host layer must create the Intent and own
    /// the cancellation sender; the caller cannot renew a permit.
    pub async fn send_with_fixed_lease<A,H>(&mut self,session:&SessionId,correlation:CorrelationId,
        intent:codex_runner::Intent,authority:&mut A,driver:&mut H,
        startup_decoder:&mut wire_startup::Decoder,decoder:&mut wire_v2::Decoder,
        clock:&impl Clock,registration_evidence:EvidenceId,
        cancel:tokio::sync::watch::Receiver<bool>,
    )->Result<codex_runner::Completed,Error>
    where A:admission::Authority+journal_host::Authority+retirement::RetainedExitAuthority,
        H:turn_driver::Host,
    {
        self.principal().await?;
        let mut observer=codex_runner::FixedObserver::from_intent(&intent,clock,cancel)
            .map_err(|e|Error::Driver(crate::codex_driver::Error::Driver(e)))?;
        self.send(session,correlation,intent,authority,driver,startup_decoder,decoder,
            &mut observer,clock,registration_evidence).await
    }

    /// Single projected principal-local intent construction and dispatch
    /// route. New threads use the persisted projection automatically;
    /// legacy checkpoint IDs require explicit reviewed migration.
    /// Independent deployment/peer policy and real conversation/effect
    /// callbacks remain required; never takes an IPC grant.
    pub async fn prepare_and_send<A,H,I>(&mut self,session:&SessionId,correlation:CorrelationId,
        input:crate::codex_intent::Input,intent_authority:&mut I,authority:&mut A,driver:&mut H,
        startup_decoder:&mut wire_startup::Decoder,decoder:&mut wire_v2::Decoder,
        clock:&impl Clock,registration_evidence:EvidenceId,progress:crate::codex_progress::Writer,
    )->Result<codex_runner::Completed,Error>
    where A:admission::Authority+journal_host::Authority+retirement::RetainedExitAuthority,
        H:turn_driver::Host,I:crate::codex_intent::Authority,
    {
        let selection=&input.request.selection;
        if !progress.matches(&self.owner,&selection.scope.conversation,&selection.run){
            return Err(Error::Principal);
        }
        let request=&input.request;
        if let Some(link)=&request.existing_link{
            let (saved,_)=self.resume_metadata(session,&request.selection,&request.segment,clock).await?;
            if saved.protocol!=link.protocol||saved.mapping!=link.mapping
                ||wire_v2::projection::mapping_digest(&link.protocol).map_err(|_|Error::RecoveryRequired)?!=link.mapping.native{
                return Err(Error::RecoveryRequired);
            }
        }
        let projection=wire_v2::projection::Projection::new(&request.selection,&request.segment.thread,
            request.connection.clone(),request.existing_link.as_ref().map(|l|l.protocol.clone()))
            .map_err(|_|Error::RecoveryRequired)?;
        let mut mapped=wire_v2::projection::Projected::new(authority,projection);
        let intent=self.prepare_intent(session,input,intent_authority,clock).await?;
        self.send_with_progress(session,correlation,intent,&mut mapped,driver,startup_decoder,decoder,
            clock,registration_evidence,progress).await
    }

    /// Compatibility spelling used by earlier callers; there is now only
    /// one projected foreground route, not a second controller.
    pub async fn prepare_and_send_projected<A,H,I>(&mut self,session:&SessionId,correlation:CorrelationId,
        input:crate::codex_intent::Input,intent_authority:&mut I,authority:&mut A,driver:&mut H,
        startup_decoder:&mut wire_startup::Decoder,decoder:&mut wire_v2::Decoder,
        clock:&impl Clock,registration_evidence:EvidenceId,progress:crate::codex_progress::Writer,
    )->Result<codex_runner::Completed,Error>
    where A:admission::Authority+journal_host::Authority+retirement::RetainedExitAuthority,
        H:turn_driver::Host,I:crate::codex_intent::Authority,
    {
        self.prepare_and_send(session,correlation,input,intent_authority,authority,driver,
            startup_decoder,decoder,clock,registration_evidence,progress).await
    }

    /// Local UI stream and cancellation channel. Commit is reported only
    /// after the broker receipt and F01 assistant-message transaction.
    pub async fn send_with_progress<A,H>(&mut self,session:&SessionId,correlation:CorrelationId,
        intent:codex_runner::Intent,authority:&mut A,driver:&mut H,
        startup_decoder:&mut wire_startup::Decoder,decoder:&mut wire_v2::Decoder,
        clock:&impl Clock,registration_evidence:EvidenceId,mut progress:crate::codex_progress::Writer,
    )->Result<codex_runner::Completed,Error>
    where A:admission::Authority+journal_host::Authority+retirement::RetainedExitAuthority,H:turn_driver::Host,
    {
        let selection=&intent.request.selection;
        if !progress.matches(&self.owner,&selection.scope.conversation,&selection.run){
            return Err(Error::Principal);
        }
        // Capture the exact prior prefix before the next prompt enters F01.
        // The lower send path checks it again and commits by CAS.
        let prior=if matches!(intent.request.segment.thread.origin(),ai_provider_gateway::ThreadOrigin::New)
            &&intent.request.existing_link.as_ref().is_some_and(|l|l.protocol.as_str().starts_with("ct-")){
            self.principal().await?;
            Some(self.db.provider_transcript(self.local.storage(),&self.owner,&selection.scope.conversation).await?)
        }else{None};
        let cancel=progress.start();
        let result={
            let mut observed=crate::codex_progress::Host{inner:driver,progress:&mut progress,prior};
            self.send_with_fixed_lease(session,correlation,intent,authority,&mut observed,
                startup_decoder,decoder,clock,registration_evidence,cancel).await
        };
        if let Ok(completed)=&result{progress.committed(&completed.report);}
        result
    }

    /// Close never implicitly activates or removes credentials.
    pub async fn shutdown(self, clock: &impl Clock) -> Result<(), Error> {
        let Self { service, registry, journal, profile_anchor, pool, book, db, .. } = self;
        let result = service.lock().await.set_available(clock.now_ms()?, false, true).await;
        drop(service); drop(registry); drop(journal); drop(profile_anchor); drop(pool); drop(book);
        db.close().await;
        result?;
        Ok(())
    }
}
pub trait StartupAuthority {
    /// Inspect actual process containment, previous profile claims and
    /// pending callbacks for the exact principal. No boolean supplied by
    /// an IPC requester can satisfy this check.
    fn verify_no_old_workers(&mut self, owner: &OwnerId,
        profile_anchor: ai_provider_gateway::codex::checkpoint::Anchor, now: u64) -> Result<EvidenceId, Error>;
}

#[cfg(all(target_os="linux",feature = "linux-codex-store"))]
impl Installation {
    /// Real Linux Secret Service witness; boundary review is provided by
    /// authenticated host configuration, not the model or an IPC flag.
    pub fn linux(owner: OwnerId, installation: [u8;32], collection: &str,
        boundary_verified: bool) -> Result<Self, Error> {
        let witness = Configuration::linux_anchor_store(owner.clone(), installation, collection, boundary_verified)?;
        Ok(Self { owner, installation, witness })
    }
}

#[cfg(all(target_os="linux",feature = "linux-codex-store"))]
impl Runtime<ai_provider_gateway::credential_vault::linux_store::LinuxStore> {
    /// Concrete Secret Service composition. Distinct pre-provisioned
    /// collections are required. The local operator/host must have reviewed
    /// persistence, access and the independent backup boundary.
    pub async fn open_linux(db: Instance, owner: OwnerId, installation: [u8;32],
        witness_collection: &str, credential_collection: &str,
        boundary_confirmed: bool, mode: Mode, limits: Limits, clock: &impl Clock,
    ) -> Result<Opened<ai_provider_gateway::credential_vault::linux_store::LinuxStore>, Error> {
        if !boundary_confirmed || witness_collection == credential_collection
            || !db.local_owner_matches(local_uid()?, &owner).await? { return Err(Error::Principal); }
        if !db.provider_schema_ready().await? { return Err(Error::SchemaPending); }
        let install = Installation::linux(owner, installation, witness_collection, true)?;
        Self::open(db, install, mode, limits, clock, ||
            ai_provider_gateway::credential_vault::linux_store::LinuxStore::open(credential_collection, true)).await
    }
}

#[cfg(all(windows,feature="windows-codex-store"))]
impl Runtime<ai_provider_gateway::credential_vault::windows_store::WindowsStore>{
    /// Explicit Windows startup under authenticated SID and the one F01
    /// storage lease. Inspect ACLs before opening SQLite, then recheck.
    /// F01 migration 0045 must already be installed by the F01 migrator.
    /// The caller supplies independent installation identity and a verified
    /// private root; no automatic recovery, fake UID or fallback keyring.
    pub async fn open_windows(path:&Path,principal:Principal,installation:[u8;32],
        boundary_confirmed:bool,mode:Mode,limits:Limits,clock:&impl Clock)
        ->Result<Opened<ai_provider_gateway::credential_vault::windows_store::WindowsStore>,Error>{
        if !boundary_confirmed||installation==[0;32]{return Err(Error::Principal);}
        principal.revalidate().map_err(Error::Registry)?;
        let owner=principal.owner().map_err(Error::Registry)?;
        let local=LocalPrincipal{windows:principal,owner:owner.clone()};
        local.private_db(path)?;
        let db=Instance::open(path).await?;
        local.private_db(db.directory())?;
        if !db.windows_provider_schema_ready().await?{return Err(Error::SchemaPending);}
        if mode==Mode::ProvisionConfirmed{
            db.bind_windows_provider_owner(&owner,true).await?;
        }
        if !db.provider_owner_matches(local.storage(),&owner).await?{return Err(Error::Principal);}
        let witness=Configuration::windows_anchor_store(owner.clone(),installation,true)?;
        Self::open_local(db,Installation{owner,installation,witness},local,mode,limits,clock,
            ai_provider_gateway::credential_vault::windows_store::WindowsStore::open).await
    }
}
