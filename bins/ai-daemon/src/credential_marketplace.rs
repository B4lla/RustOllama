//! Connect F17 account removal to the principal-wide credential authority.
//! The caller is the authenticated host, not a model or a remote worker.
//! Local tool exposure alone is not credential revocation.
use ai_provider_gateway::{
    AccountId, AccountKey, ProviderId,
    credential_broker::{Grant, host},
    credential_vault::OsStore,
};
use ai_tool_broker::connectors::{Binding, ConnectorManager, Error as CatalogError};

#[derive(Debug)]
pub enum Error {
    Denied,
    Unsupported,
    Stale,
    Catalog(CatalogError),
    Authority(host::Error),
    /// Durable authority may already have changed. Refresh the projection;
    /// never restore an old account binding to compensate.
    Projection(CatalogError),
}

pub struct Revocation {
    pub revision: u64,
    pub stop_grants: Vec<Grant>,
}

fn reviewed_account(
    manager: &mut ConnectorManager,
    binding: &Binding,
    expected: u64,
    now: u64,
    confirmed: bool,
) -> Result<AccountKey, Error> {
    if !confirmed {
        return Err(Error::Denied);
    }
    // Only the providers owned by the F18 typed connector registry.
    // Other connectors must use their own verified authority.
    if !matches!(binding.key.connector.as_str(), "vercel" | "neon" | "stripe") {
        return Err(Error::Unsupported);
    }
    let snapshot = manager.selection_snapshot(now, true).map_err(Error::Catalog)?;
    if snapshot.revision != expected || !snapshot.connectors.iter().any(|entry| {
        entry.accounts.iter().any(|account| &account.binding == binding)
    }) {
        return Err(Error::Stale);
    }
    Ok(AccountKey {
        owner: manager.scope().owner.clone(),
        provider: ProviderId::parse(&binding.key.connector).map_err(|_| Error::Denied)?,
        account: AccountId::parse(&binding.key.account).map_err(|_| Error::Denied)?,
    })
}

/// The host must authorize the exact *principal-wide account* revocation,
/// not just removal of one conversation's exposure. Hold the authenticated
/// manager and shared credential service guards through this call.
/// Revokes durable grants first and removes local exposure only afterwards.
/// F18 verifies owner, journal integrity, and signals running supervisors.
/// Does not erase the OS credential or claim remote token invalidation;
/// those require separate, explicitly reviewed cleanup.
pub async fn revoke_account<B: OsStore>(
    manager: &mut ConnectorManager,
    authority: &mut host::Service<B>,
    binding: &Binding,
    expected: u64,
    now: u64,
    confirmed: bool,
) -> Result<Revocation, Error> {
    let account = reviewed_account(manager, binding, expected, now, confirmed)?;
    let result = authority.revoke_account(now, &account).await;
    // Even on uncertain persistence, suppress stale local tool exposure.
    // Do not retry the authority or claim success until it is reconciled.
    let projection = manager.disable_account_exposure(&binding.key, expected, true);
    let stop_grants = result.map_err(Error::Authority)?;
    let revision = projection.map_err(Error::Projection)?;
    Ok(Revocation { revision, stop_grants })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ai_tool_broker::{
        Scope,
        connectors::{AccountKey as CatalogAccount, Environment, Manifest, Transport},
    };

    #[test]
    fn exact_binding_revision_and_confirmation_are_required() {
        let scope = Scope::parse_operator_scope("owner", "workspace", None, "conversation")
            .unwrap();
        let mut manager = ConnectorManager::new(scope, [1; 32]).unwrap();
        manager.install_reviewed(Manifest {
            connector: "vercel".into(),
            version: "1".into(),
            manifest_sha256: [2; 32],
            transport: Transport::RemoteHttp,
        }).unwrap();
        let binding = Binding {
            key: CatalogAccount { connector: "vercel".into(), account: "account".into() },
            manifest_sha256: [2; 32],
            target_sha256: [3; 32],
            environment: Environment::Development,
            policy_revision: 1,
        };
        manager.observe_connection(binding.clone(), vec![], 10, 100).unwrap();
        let revision = manager.selection_snapshot(10, true).unwrap().revision;
        assert!(matches!(reviewed_account(&mut manager, &binding, revision, 10, false), Err(Error::Denied)));
        assert!(matches!(reviewed_account(&mut manager, &binding, revision - 1, 10, true), Err(Error::Stale)));
        let mut other = binding.clone();
        other.target_sha256 = [4; 32];
        assert!(matches!(reviewed_account(&mut manager, &other, revision, 10, true), Err(Error::Stale)));
        let key = reviewed_account(&mut manager, &binding, revision, 10, true).unwrap();
        assert_eq!(key.owner.as_str(), "owner");
        assert_eq!(key.provider.as_str(), "vercel");
        assert_eq!(key.account.as_str(), "account");
    }
}


/// In-process consumer for F17 discovery, schema publication and session
/// retirement. Not exposed to model RPC. The authenticated application
/// must supply a live principal/account fence and hold shared guards.
#[cfg(feature = "marketplace-mcp-lab")]
pub mod mcp_sessions {
    use crate::operational_policy::Effective;
    use ai_tool_broker::{
        Approval, Decision, Request, Action,
        connector_oauth::{Binding, custody::Book},
        connector_session::{self as session, Error, Host},
        connectors::{Binding as ToolBinding, ConnectorManager, Exposure, selection::{AccountSettings, Change, AuthorizedSelection, ToolSetting}},
        mcp_call::{self, Profile},
        toolset::{ToolDescriptor, ToolExposureMode},
        mcp_discovery::{self as mcp, ReviewedTool, Target},
        mcp_legacy::{self, close::Outcome},
        web_policy::RemotePolicy,
    };
    use std::future::Future;

    /// Implement in the trusted application, not from caller booleans.
    /// current must revalidate the exact account epoch, settings revision,
    /// policy revision and authenticated scope on every observation.
    pub trait Authority {
        fn current(&mut self, binding: &Binding, settings_revision: u64) -> Option<u64>;
        fn approve(
            &mut self, binding: &Binding, settings_revision: u64,
            request: &Request, description: &str, deadline: u64,
        ) -> Result<Approval, Error>;
        fn allows_schema(
            &mut self, binding: &Binding, settings_revision: u64,
            tool: &ToolBinding, reviewed: &ReviewedTool,
        ) -> bool;
    }

    /// Trusted F10/PR13 consumer. Must check the live tool handle, schema
    /// and exact arguments offline, then apply result/secret policy.
    /// No default implementation that grants access.
    pub trait CallAuthority: Authority {
        fn validate_read(
            &mut self, binding: &Binding, settings_revision: u64,
            descriptor: &ToolDescriptor, schema: &[u8], arguments: &mcp_call::Value,
        ) -> bool;
        fn review_output(
            &mut self, binding: &Binding, settings_revision: u64,
            output: mcp_call::Output,
        ) -> Result<mcp_call::Output, Error>;
    }

    /// Current upper grants must permit both the descriptor and the exact
    /// requested exposure mode. An exposure never grants invocation.
    pub trait SelectionAuthority: Authority {
        fn allows_exposure(
            &mut self, binding: &Binding, settings_revision: u64,
            descriptor: &ToolDescriptor, mode: ToolExposureMode,
        ) -> bool;
    }

    use ai_persistence::{Instance,remote_tool_preferences as saved};

    fn mode(m:ToolExposureMode)->saved::Mode{
        match m{ToolExposureMode::Off=>saved::Mode::Off,ToolExposureMode::OnDemand=>saved::Mode::OnDemand,
            ToolExposureMode::AlwaysExposed=>saved::Mode::AlwaysExposed}
    }
    fn action(a:Action)->&'static str{
        match a{Action::Read=>"read",Action::Write=>"write",Action::Execute=>"execute",
            Action::Network=>"network",Action::Credential=>"credential",Action::Delete=>"delete",
            Action::GitMutation=>"git_mutation",Action::Install=>"install"}
    }
    fn exact_saved_modes(rows:&saved::Snapshot,settings:&[ToolSetting])->bool{
        rows.tools.len()==settings.len()&&rows.tools.iter().all(|row|{
            settings.iter().any(|t|t.descriptor.key.name==row.id
                &&t.descriptor.schema_sha256==row.schema&&action(t.descriptor.action)==row.action
                &&mode(t.mode)==row.mode)
        })
    }

    /// The mutable manager fence also protects cancellation: if the SQL
    /// commit or post-commit recheck is interrupted, old exposure cannot
    /// survive as a stale live grant. The caller must rediscover/reconcile.
    struct SelectionFence<'a>{
        manager:&'a mut ConnectorManager,
        key:ai_tool_broker::connectors::AccountKey,
        armed:bool,
    }
    impl Drop for SelectionFence<'_>{
        fn drop(&mut self){
            if self.armed{let _=self.manager.disconnect(&self.key);}
        }
    }

    struct FencedHost<'a, A> {
        binding: &'a Binding,
        effective: &'a Effective,
        authority: &'a mut A,
        last: u64,
        blocked: bool,
    }

    impl<A: Authority> Host for FencedHost<'_, A> {
        fn current(&mut self) -> Option<u64> {
            if self.blocked {
                return None;
            }
            let now = self.authority.current(self.binding, self.effective.revision)
                .filter(|n| *n > 0 && *n >= self.last);
            match now {
                Some(t) => { self.last = t; Some(t) }
                None => { self.blocked = true; None }
            }
        }

        fn approve(
            &mut self, request: &Request, description: &str, deadline: u64,
        ) -> Result<Approval, Error> {
            if request.scope != self.binding.scope
                || !matches!(request.action, Action::Network | Action::Credential | Action::Read | Action::Write)
                || self.effective.policy.decide(request) != Decision::Ask
                || !self.current().is_some_and(|t| t < deadline)
            {
                return Err(Error::Denied);
            }
            let approval = self.authority.approve(
                self.binding, self.effective.revision, request, description, deadline,
            )?;
            if !self.current().is_some_and(|t| t < deadline) {
                return Err(Error::Expired);
            }
            Ok(approval)
        }

        fn open_authorization(&mut self, _: &str) -> Result<(), Error> {
            // This discovery-only adapter cannot launch OAuth or exchange
            // credentials without a separate durable lifecycle consumer.
            Err(Error::Denied)
        }
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Protocol {
        Stateless,
        Streamable2025(mcp_legacy::Version),
    }

    /// Keep the opaque protocol handle in the host, never serialize it.
    pub enum Discovery {
        Stateless(mcp::Snapshot),
        Streamable2025(mcp_legacy::Completed),
    }

    impl Discovery {
        pub fn snapshot(&self) -> &mcp::Snapshot {
            match self {
                Self::Stateless(s) => s,
                Self::Streamable2025(s) => s.snapshot(),
            }
        }
    }

    /// Consumes the live network policy and intersects it with saved
    /// settings. A restrictive owner preference cannot grant authority.
    pub struct Context<'a, A> {
        remote: RemotePolicy,
        host: FencedHost<'a, A>,
    }

    impl<'a, A: Authority> Context<'a, A> {
        pub fn new(
            manager: &ConnectorManager, binding: &'a Binding,
            effective: &'a Effective, mut remote: RemotePolicy,
            authority: &'a mut A,
        ) -> Result<Self, Error> {
            if manager.scope() != &binding.scope || binding.scope.conversation.is_none()
                || !effective.restrictions.remote_network
                || !effective.restrictions.credential_operations
                || effective.browser_ceiling.is_none()
            {
                return Err(Error::Denied);
            }
            effective.restrict_browser(&mut remote, &binding.scope, true)
                .map_err(|_| Error::Denied)?;
            let (enabled, _, _) = remote.settings(&binding.scope, true)
                .map_err(|_| Error::Denied)?;
            if !enabled {
                return Err(Error::Denied);
            }
            let mut host = FencedHost {
                binding, effective, authority, last: 0, blocked: false,
            };
            host.current().ok_or(Error::Expired)?;
            Ok(Self { remote, host })
        }

        async fn persisted_account(&mut self,db:&Instance,uid:u32,scope:&saved::SessionScope,
            target:&Target,deadline:u64)->Result<saved::AccountObservation,Error>{
            self.check_target(target)?;
            let b=self.host.binding;
            if b.scope.conversation.as_ref()!=Some(&scope.conversation)||b.scope.workspace!=scope.workspace
                ||b.scope.project!=scope.project{return Err(Error::Denied);}
            let now=self.host.current().filter(|n|*n<deadline).ok_or(Error::Expired)?;
            let settings=db.operational_settings_for_owner(uid,b.scope.owner.as_str()).await.map_err(|_|Error::Denied)?;
            if settings.revision!=self.host.effective.revision{return Err(Error::Denied);}
            let observed=db.verify_remote_account(uid,b.scope.owner.as_str(),scope,&b.connector,&b.account,
                b.account_epoch,b.manifest,now).await.map_err(|_|Error::Stale)?;
            let environment=match target.binding.environment{
                ai_tool_broker::connectors::Environment::Development=>"development",
                ai_tool_broker::connectors::Environment::Test=>"test",
                ai_tool_broker::connectors::Environment::Production=>"production",
            };
            if observed.environment!=environment{return Err(Error::Denied);}
            self.host.current().filter(|n|*n<deadline).ok_or(Error::Expired)?;
            Ok(observed)
        }

        /// Product-facing discovery before a sealed catalog exists. Never
        /// release a discovery snapshot after account/activation drift.
        pub async fn discover_persisted<C,F>(&mut self,db:&Instance,uid:u32,scope:&saved::SessionScope,
            manager:&mut ConnectorManager,book:&mut Book,target:&Target,protocol:Protocol,
            deadline:u64,cancel:F)->Result<Discovery,Error>
        where C:Future<Output=()>,F:FnMut()->C{
            self.check_target(target)?;
            let mut fence=SelectionFence{manager,key:target.binding.key.clone(),armed:true};
            let before=self.persisted_account(db,uid,scope,target,deadline).await?;
            let result=self.discover(fence.manager,book,target,protocol,deadline,cancel).await?;
            if self.persisted_account(db,uid,scope,target,deadline).await?!=before{return Err(Error::Stale);}
            fence.armed=false;
            Ok(result)
        }

        /// One profile per attempt, no fallback after any error.
        pub async fn discover<C, F>(
            &mut self, manager: &mut ConnectorManager, book: &mut Book,
            target: &Target, protocol: Protocol, deadline: u64, cancel: F,
        ) -> Result<Discovery, Error>
        where C: Future<Output = ()>, F: FnMut() -> C,
        {
            let binding = self.host.binding;
            let policy = &self.host.effective.policy;
            match protocol {
                Protocol::Stateless => session::discover(
                    manager, book, binding, target, &self.remote, policy,
                    deadline, &mut self.host, true, cancel,
                ).await.map(Discovery::Stateless),
                Protocol::Streamable2025(version) => session::discover_legacy(
                    manager, book, binding, target, version, &self.remote, policy,
                    deadline, &mut self.host, true, cancel,
                ).await.map(Discovery::Streamable2025),
            }
        }

        /// Review exact schemas before publishing inactive descriptors.
        /// This does not select modes, issue grants or execute tools.
        pub fn publish(
            &mut self, manager: &mut ConnectorManager, book: &mut Book,
            target: &Target, discovery: &Discovery, reviewed: &[ReviewedTool],
            expected: [u8; 32],
        ) -> Result<(), Error> {
            self.host.current().ok_or(Error::Expired)?;
            let binding = self.host.binding;
            let revision = self.host.effective.revision;
            if reviewed.len() > 256 || expected != discovery.snapshot().digest()
                || target.scope != binding.scope
                || target.binding.key.connector != binding.connector
                || target.binding.key.account != binding.account
                || target.binding.manifest_sha256 != binding.manifest
                || target.binding.policy_revision != binding.policy_revision
                || target.account_epoch != binding.account_epoch
            {
                return Err(Error::Denied);
            }
            // Validate upper grants before sampling the final clock. The
            // synchronous projection is serialized by the caller's guard.
            for schema in reviewed {
                if !self.host.authority.allows_schema(binding, revision, &target.binding, schema) {
                    return Err(Error::Denied);
                }
                self.host.current().ok_or(Error::Expired)?;
            }
            let now = self.host.current().ok_or(Error::Expired)?;
            session::publish(
                manager, book, binding, target, discovery.snapshot(), reviewed,
                expected, now, true, |_, _| true,
            )
        }

        /// Persist the reviewed catalog and its descriptors before any
        /// durable selection can be enabled. Initial tool modes are Off.
        /// Session and account authority remain external to this projection.
        pub async fn publish_persisted(
            &mut self,db:&mut Instance,uid:u32,scope:&saved::SessionScope,
            manager:&mut ConnectorManager,book:&mut Book,target:&Target,
            discovery:&Discovery,reviewed:&[ReviewedTool],expected:[u8;32],
            expected_catalog_no:u64,
        )->Result<u64,Error>{
            self.check_target(target)?;
            let binding=self.host.binding;
            if binding.scope.conversation.as_ref()!=Some(&scope.conversation)
                ||binding.scope.workspace!=scope.workspace||binding.scope.project!=scope.project{
                return Err(Error::Denied);
            }
            let mut fence=SelectionFence{manager,key:target.binding.key.clone(),armed:true};
            let account_before=self.persisted_account(db,uid,scope,target,u64::MAX).await?;
            self.publish(fence.manager,book,target,discovery,reviewed,expected)?;
            let (_,account)=self.selections(fence.manager,book,target)?;
            if account.tools.iter().any(|t|t.mode!=ToolExposureMode::Off){return Err(Error::Stale);}
            let mut tools:Vec<saved::Tool>=account.tools.iter().map(|t|saved::Tool{
                id:t.descriptor.key.name.clone(),schema:t.descriptor.schema_sha256,
                action:action(t.descriptor.action).into(),version:0,mode:saved::Mode::Off,
            }).collect();
            tools.sort_by(|a,b|a.id.cmp(&b.id));
            let catalog=saved::Catalog{installation:binding.connector.clone(),account:binding.account.clone(),
                epoch:binding.account_epoch,digest:expected,manifest:binding.manifest};
            let now=self.host.current().ok_or(Error::Expired)?;
            if fence.manager.discovery_digest(&target.binding,now).map_err(|_|Error::Stale)?!=expected{
                return Err(Error::Stale);
            }
            let saved=db.seal_remote_tool_catalog(uid,binding.scope.owner.as_str(),scope,&catalog,
                expected_catalog_no,account.expires_ms,&tools,now).await.map_err(|_|Error::Stale)?;
            let revision=self.host.effective.revision;
            for schema in reviewed{
                if !self.host.authority.allows_schema(binding,revision,&target.binding,schema){
                    return Err(Error::Denied);
                }
                self.host.current().filter(|n|*n<saved.expires_ms).ok_or(Error::Expired)?;
            }
            let (_,live)=self.selections(fence.manager,book,target)?;
            if !exact_saved_modes(&saved,&live.tools){return Err(Error::Stale);}
            let now=self.host.current().ok_or(Error::Expired)?;
            if now>=saved.expires_ms||fence.manager.discovery_digest(&target.binding,now).map_err(|_|Error::Stale)?!=expected{
                return Err(Error::Stale);
            }
            if self.persisted_account(db,uid,scope,target,saved.expires_ms).await?!=account_before{return Err(Error::Stale);}
            fence.armed=false;
            Ok(saved.catalog_no)
        }

        /// Restrict every account-scoped operation to this authenticated
        /// credential binding, not merely the conversation identity.
        fn check_target(&self, target: &Target) -> Result<(), Error> {
            let b = self.host.binding;
            if target.scope != b.scope
                || target.binding.key.connector != b.connector
                || target.binding.key.account != b.account
                || target.binding.manifest_sha256 != b.manifest
                || target.binding.policy_revision != b.policy_revision
                || target.account_epoch != b.account_epoch
            {
                return Err(Error::Denied);
            }
            Ok(())
        }

        /// Account-scoped UI projection. Never include other accounts or
        /// claim a live connection from a stale manager observation.
        pub fn selections(
            &mut self, manager: &mut ConnectorManager, book: &mut Book,
            target: &Target,
        ) -> Result<(u64, AccountSettings), Error> {
            self.check_target(target)?;
            let now = self.host.current().ok_or(Error::Expired)?;
            let binding = self.host.binding;
            book.token(manager, binding, &target.endpoint, target.authorization, now)
                .map_err(Error::OAuth)?;
            let snapshot = manager.selection_snapshot(now, true)
                .map_err(|_| Error::Stale)?;
            let account = snapshot.connectors.into_iter()
                .flat_map(|c| c.accounts)
                .find(|a| a.binding == target.binding)
                .ok_or(Error::Stale)?;
            let final_now = self.host.current().ok_or(Error::Expired)?;
            if final_now >= account.expires_ms {
                return Err(Error::Expired);
            }
            book.token(manager, binding, &target.endpoint, target.authorization, final_now)
                .map_err(Error::OAuth)?;
            Ok((snapshot.revision, account))
        }

        /// Atomic mode change after a private review of the exact old and
        /// new modes. No direct mutation API or unreviewed activation.
        fn authorize_modes(
            &mut self, manager: &mut ConnectorManager, book: &mut Book,
            target: &Target, expected: u64, changes: &[Change],
            disable_all: bool,
        ) -> Result<AuthorizedSelection, Error>
        where A: SelectionAuthority,
        {
            self.check_target(target)?;
            let now = self.host.current().ok_or(Error::Expired)?;
            let binding = self.host.binding;
            let expiry = book.token(manager, binding, &target.endpoint, target.authorization, now)
                .map_err(Error::OAuth)?.expires();
            let review = manager.preview_selection_fresh(
                &target.binding, expected, changes, disable_all, now, true,
            ).map_err(|_| Error::Stale)?;
            let deadline = expiry.min(review.expires_ms());
            let revision = self.host.effective.revision;
            for setting in review.requested() {
                if setting.mode != ToolExposureMode::Off
                    && !self.host.authority.allows_exposure(binding, revision, &setting.descriptor, setting.mode)
                {
                    return Err(Error::Denied);
                }
                self.host.current().filter(|t| *t < deadline).ok_or(Error::Expired)?;
            }
            let mut description = format!(
                "Review tool exposure changes for {}/{} (no execution permission):",
                binding.connector, binding.account,
            );
            for (old, new) in review.previous().iter().zip(review.requested()) {
                if old.mode != new.mode {
                    description.push_str(&format!(
                        "\n{}: {:?} -> {:?}", new.descriptor.key.name, old.mode, new.mode,
                    ));
                }
            }
            let approval = self.host.approve(review.request(), &description, deadline)?;
            // Consent may take time. Revalidate ALL retained enabled modes
            // and credential lifetime before committing the atomic change.
            for setting in review.requested() {
                if setting.mode != ToolExposureMode::Off
                    && !self.host.authority.allows_exposure(binding, revision, &setting.descriptor, setting.mode)
                {
                    return Err(Error::Denied);
                }
                self.host.current().filter(|t| *t < deadline).ok_or(Error::Expired)?;
            }
            let now = self.host.current().filter(|t| *t < deadline).ok_or(Error::Expired)?;
            book.token(manager, binding, &target.endpoint, target.authorization, now)
                .map_err(Error::OAuth)?;
            manager.authorize_selection(
                review, &target.binding, &self.host.effective.policy, approval, now, true,
                |_, _| true,
            ).map_err(|_| Error::Stale)
        }

        pub fn select(
            &mut self, manager:&mut ConnectorManager, book:&mut Book,
            target:&Target, expected:u64, changes:&[Change], disable_all:bool,
        )->Result<u64,Error> where A:SelectionAuthority {
            let authorized=self.authorize_modes(manager,book,target,expected,changes,disable_all)?;
            let now=self.host.current().ok_or(Error::Expired)?;
            manager.project_selection(authorized,&target.binding,now,true,|_,_|true)
                .map_err(|_|Error::Stale)
        }

        /// Persist all modes as a single transaction on the F01 sealed
        /// catalog. The caller supplies an authenticated logical session
        /// (not a guessed conversion of the conversation ID). No modes
        /// become live until durable readback and renewed upper checks.
        pub async fn select_persisted(
            &mut self,db:&mut Instance,uid:u32,scope:&saved::SessionScope,
            manager:&mut ConnectorManager,book:&mut Book,target:&Target,
            expected:u64,changes:&[Change],disable_all:bool,
        )->Result<u64,Error> where A:SelectionAuthority {
            self.check_target(target)?;
            let binding=self.host.binding;
            if binding.scope.conversation.as_ref()!=Some(&scope.conversation)
                ||binding.scope.workspace!=scope.workspace||binding.scope.project!=scope.project{
                return Err(Error::Denied);
            }
            let mut fence=SelectionFence{manager,key:target.binding.key.clone(),armed:true};
            let account_before=self.persisted_account(db,uid,scope,target,u64::MAX).await?;
            let now=self.host.current().ok_or(Error::Expired)?;
            let digest=fence.manager.discovery_digest(&target.binding,now).map_err(|_|Error::Stale)?;
            let catalog=saved::Catalog{installation:binding.connector.clone(),account:binding.account.clone(),
                epoch:binding.account_epoch,digest,manifest:binding.manifest};
            let before=db.read_remote_tool_preferences(uid,binding.scope.owner.as_str(),scope,&catalog,now)
                .await.map_err(|_|Error::Stale)?;
            let authorized=self.authorize_modes(fence.manager,book,target,expected,changes,disable_all)?;
            if !exact_saved_modes(&before,authorized.previous()){return Err(Error::Stale);}
            let requested:Vec<saved::Mode>=before.tools.iter().map(|row|{
                authorized.requested().iter().find(|t|t.descriptor.key.name==row.id)
                    .map(|t|mode(t.mode)).ok_or(Error::Stale)
            }).collect::<Result<_,_>>()?;
            let deadline=authorized.expires_ms().min(before.expires_ms);
            if self.persisted_account(db,uid,scope,target,deadline).await?!=account_before{return Err(Error::Stale);}
            let now=self.host.current().filter(|n|*n<deadline).ok_or(Error::Expired)?;
            book.token(fence.manager,binding,&target.endpoint,target.authorization,now).map_err(Error::OAuth)?;
            let saved=db.commit_remote_tool_preferences(uid,binding.scope.owner.as_str(),scope,&catalog,&before,&requested,now)
                .await.map_err(|_|Error::Stale)?;
            if !exact_saved_modes(&saved,authorized.requested()){return Err(Error::Stale);}
            let revision=self.host.effective.revision;
            for setting in authorized.requested(){
                if setting.mode!=ToolExposureMode::Off&&!self.host.authority.allows_exposure(binding,revision,&setting.descriptor,setting.mode){
                    return Err(Error::Denied);
                }
                self.host.current().filter(|t|*t<deadline).ok_or(Error::Expired)?;
            }
            let now=self.host.current().filter(|t|*t<deadline).ok_or(Error::Expired)?;
            book.token(fence.manager,binding,&target.endpoint,target.authorization,now).map_err(Error::OAuth)?;
            if fence.manager.discovery_digest(&target.binding,now).map_err(|_|Error::Stale)?!=digest{
                return Err(Error::Stale);
            }
            if self.persisted_account(db,uid,scope,target,deadline).await?!=account_before{return Err(Error::Stale);}
            let now=self.host.current().filter(|n|*n<deadline).ok_or(Error::Expired)?;
            book.token(fence.manager,binding,&target.endpoint,target.authorization,now).map_err(Error::OAuth)?;
            let revision=fence.manager.project_selection(authorized,&target.binding,now,true,|_,_|true)
                .map_err(|_|Error::Stale)?;
            fence.armed=false;
            Ok(revision)
        }

        /// Read-only execution with live schema/handle authorization,
        /// exact user approval and output review before leaving the daemon.
        pub async fn invoke_read<C, F>(
            &mut self, manager: &mut ConnectorManager, book: &mut Book,
            target: &Target, discovery: &Discovery, exposure: Exposure,
            arguments_json: &str, deadline: u64, cancel: F,
        ) -> Result<mcp_call::Output, Error>
        where A: CallAuthority, C: Future<Output = ()>, F: FnMut() -> C,
        {
            let now = self.host.current().ok_or(Error::Expired)?;
            let binding = self.host.binding;
            let revision = self.host.effective.revision;
            if target.scope != binding.scope
                || target.binding.key.connector != binding.connector
                || target.binding.key.account != binding.account
                || target.binding.manifest_sha256 != binding.manifest
                || target.binding.policy_revision != binding.policy_revision
                || target.account_epoch != binding.account_epoch
            {
                return Err(Error::Denied);
            }
            let profile = match discovery {
                Discovery::Stateless(s) => Profile::Stateless(s),
                Discovery::Streamable2025(s) => Profile::Streamable2025(s),
            };
            let plan = mcp_call::Plan::prepare_json(
                manager, target, profile, exposure, arguments_json, now, deadline,
                |descriptor, schema, args| self.host.authority.validate_read(
                    binding, revision, descriptor, schema, args,
                ),
            ).map_err(Error::Call)?;
            self.host.current().ok_or(Error::Expired)?;
            let policy = &self.host.effective.policy;
            let output = session::invoke_read(
                manager, book, binding, target, plan, &self.remote, policy,
                &mut self.host, cancel,
            ).await?;
            self.host.current().ok_or(Error::Expired)?;
            let output = self.host.authority.review_output(binding, revision, output)?;
            self.host.current().ok_or(Error::Expired)?;
            Ok(output)
        }

        /// Persistent route: compare the full sealed selection before
        /// dispatch and again before releasing the reviewed result.
        /// Host must serialize external authority/account changes with
        /// dispatch; the DB comparison alone is not a network fence.
        pub async fn invoke_read_persisted<C,F>(
            &mut self,db:&Instance,uid:u32,scope:&saved::SessionScope,
            manager:&mut ConnectorManager,book:&mut Book,
            target:&Target,discovery:&Discovery,exposure:Exposure,
            arguments_json:&str,deadline:u64,cancel:F,
        )->Result<mcp_call::Output,Error>
        where A:CallAuthority,C:Future<Output=()>,F:FnMut()->C{
            self.check_target(target)?;
            let binding=self.host.binding;
            if binding.scope.conversation.as_ref()!=Some(&scope.conversation)
                ||binding.scope.workspace!=scope.workspace||binding.scope.project!=scope.project{
                return Err(Error::Denied);
            }
            let now=self.host.current().filter(|n|*n<deadline).ok_or(Error::Expired)?;
            let digest=discovery.snapshot().digest();
            let catalog=saved::Catalog{installation:binding.connector.clone(),account:binding.account.clone(),
                epoch:binding.account_epoch,digest,manifest:binding.manifest};
            let mut fence=SelectionFence{manager,key:target.binding.key.clone(),armed:true};
            let account_before=self.persisted_account(db,uid,scope,target,deadline).await?;
            let now=self.host.current().filter(|n|*n<deadline).ok_or(Error::Expired)?;
            let prior=db.read_remote_tool_preferences(uid,binding.scope.owner.as_str(),scope,&catalog,now)
                .await.map_err(|_|Error::Stale)?;
            let deadline=deadline.min(prior.expires_ms);
            let (_,live)=self.selections(fence.manager,book,target)?;
            let now=self.host.current().filter(|n|*n<deadline).ok_or(Error::Expired)?;
            if !exact_saved_modes(&prior,&live.tools)
                ||fence.manager.discovery_digest(&target.binding,now).map_err(|_|Error::Stale)?!=digest{
                return Err(Error::Stale);
            }
            let output=self.invoke_read(fence.manager,book,target,discovery,exposure,arguments_json,deadline,cancel).await?;
            let now=self.host.current().filter(|n|*n<deadline).ok_or(Error::Expired)?;
            let after=db.read_remote_tool_preferences(uid,binding.scope.owner.as_str(),scope,&catalog,now)
                .await.map_err(|_|Error::Stale)?;
            let (_,live)=self.selections(fence.manager,book,target)?;
            let now=self.host.current().filter(|n|*n<deadline).ok_or(Error::Expired)?;
            if self.persisted_account(db,uid,scope,target,deadline).await?!=account_before{return Err(Error::Stale);}
            let now=self.host.current().filter(|n|*n<deadline).ok_or(Error::Expired)?;
            book.token(fence.manager,binding,&target.endpoint,target.authorization,now).map_err(Error::OAuth)?;
            if after!=prior||!exact_saved_modes(&after,&live.tools)
                ||fence.manager.discovery_digest(&target.binding,now).map_err(|_|Error::Stale)?!=digest{
                return Err(Error::Stale);
            }
            fence.armed=false;
            Ok(output)
        }

        /// Explicit retirement of the exact stateful session and its local
        /// credential. The caller must journal intent before invoking this
        /// operation and reconcile uncertain outcomes; no remote OAuth logout.
        pub async fn close<C, F>(
            self, manager: &mut ConnectorManager, book: &mut Book,
            target: &Target, completed: mcp_legacy::Completed,
            deadline: u64, cancel: F,
        ) -> Result<Option<Outcome>, Error>
        where C: Future<Output = ()>, F: FnMut() -> C,
        {
            let Self { remote, mut host } = self;
            let binding = host.binding;
            let policy = &host.effective.policy;
            session::close_legacy(
                manager, book, binding, target, completed, &remote, policy,
                deadline, &mut host, true, cancel,
            ).await
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use ai_tool_broker::{Scope, Policy, Rule};
        use crate::operational_policy::Settings;

        struct TestAuthority {
            time: Option<u64>,
            approvals: usize,
        }
        impl Authority for TestAuthority {
            fn current(&mut self, _: &Binding, _: u64) -> Option<u64> { self.time }
            fn approve(
                &mut self, _: &Binding, _: u64, _: &Request, _: &str, _: u64,
            ) -> Result<Approval, Error> {
                self.approvals += 1;
                Err(Error::Denied)
            }
            fn allows_schema(&mut self, _: &Binding, _: u64, _: &ToolBinding, _: &ReviewedTool) -> bool {
                false
            }
        }

        #[test]
        fn scope_and_clock_failure_do_not_reach_consent_or_browser() {
            let scope = Scope::parse_operator_scope("owner", "workspace", None, "conversation").unwrap();
            let binding = Binding {
                scope: scope.clone(), connector: "vercel".into(), account: "account".into(),
                manifest: [1; 32], account_epoch: 1, policy_revision: 1,
            };
            let effective = Effective {
                revision: 1,
                policy: Policy::new(vec![Rule {
                    scope: scope.clone(), action: Action::Network,
                    decision: Decision::Ask, fingerprint: None,
                }]),
                restrictions: Settings::RESTRICTIVE,
                terminal_ceiling: None, browser_ceiling: None,
            };
            let mut authority = TestAuthority { time: Some(100), approvals: 0 };
            let mut host = FencedHost {
                binding: &binding, effective: &effective, authority: &mut authority,
                last: 0, blocked: false,
            };
            assert_eq!(host.current(), Some(100));
            let other = Scope::parse_operator_scope("other", "workspace", None, "conversation").unwrap();
            let request = Request { scope: other, action: Action::Network, fingerprint: [2; 32] };
            assert!(matches!(host.approve(&request, "foreign scope", 200), Err(Error::Denied)));
            assert_eq!(host.authority.approvals, 0);
            assert!(matches!(host.open_authorization("https://example.com"), Err(Error::Denied)));
            host.authority.time = Some(99);
            assert_eq!(host.current(), None);
            host.authority.time = Some(101);
            assert_eq!(host.current(), None);
        }
    }

}
