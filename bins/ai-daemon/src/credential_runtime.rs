//! Compose the authenticated F01 instance with the principal-local broker.
//! No default backend, implicit provisioning, grant issuance or readiness
//! claim. The production host must supply an independent anchor and real
//! OS credential backend. The canonical writer lease remains held by
//! the runtime and all live service/recovery guards.
use ai_domain::EvidenceId;
use ai_persistence::{Instance, StoreError};
use ai_provider_gateway::{
    credential_broker::{Hash, anchor, host, recovery, startup},
    credential_vault::{BackendError, OsStore},
};
use std::sync::Arc;
use tokio::sync::{Mutex, watch};

#[cfg(target_os = "linux")]
use ai_provider_gateway::credential_broker::{
    Grant,
    host::contained_git::staging::cleanup::restart::{Boundary, CustodySlot},
};

/// A daemon-owned reference to the canonical broker slot. Keep it
/// outside a replaceable Runtime until recovery/shutdown is complete.
/// No serialization or reconstruction from filesystem paths.
#[cfg(target_os = "linux")]
#[derive(Clone)]
pub struct RetainedGitCustody {
    installation: Hash,
    slot: CustodySlot,
}
#[cfg(target_os = "linux")]
impl RetainedGitCustody {
    pub fn occupied(&self) -> bool { self.slot.occupied() }
    pub(crate) fn slot(&self) -> &CustodySlot { &self.slot }
}

#[derive(Debug)]
pub enum Error {
    Storage(StoreError),
    Startup(startup::Error),
}

pub enum Startup<B> {
    Suspended(Runtime<B>),
    Recovery {
        instance: Arc<Instance>,
        installation: Hash,
        session: recovery::Session<startup::LeasedStore<B>>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shutdown {
    Suspended,
    ReconciliationRequired,
}

pub struct Runtime<B> {
    service: Arc<Mutex<host::Service<startup::LeasedStore<B>>>>,
    instance: Arc<Instance>,
    installation: Hash,
    #[cfg(target_os = "linux")]
    git_custody: RetainedGitCustody,
}

impl<B: OsStore> Startup<B> {
    /// Local inspection only; no automatic recovery or activation.
    pub async fn recovery_plan(&self) -> Result<Option<recovery::Plan>, recovery::Error> {
        match self {
            Self::Suspended(_) => Ok(None),
            Self::Recovery { session, .. } => session.plan().await.map(Some),
        }
    }

    /// Reconcile the original retained slot with a recovered journal.
    /// The caller retains its custody clone on error and must reopen
    /// the authenticated journals for a fresh plan after a failed CAS.
    #[cfg(target_os = "linux")]
    pub async fn recover_git(
        self, custody: &RetainedGitCustody, clock: &impl host::Clock,
        approval: recovery::Approval, boundary: &mut impl Boundary,
    ) -> Result<Runtime<B>, Error> {
        let Self::Recovery { instance, installation, session } = self else {
            return Err(Error::Startup(startup::Error::Invalid));
        };
        if installation != custody.installation {
            return Err(Error::Startup(startup::Error::Invalid));
        }
        let started = startup::Started::<B>::Recovery(session)
            .reconcile_git_slot(clock, approval, &custody.slot, boundary)
            .await.map_err(Error::Startup)?;
        match Runtime::classify(instance, installation, started) {
            Self::Suspended(runtime) => Ok(runtime),
            Self::Recovery { .. } => Err(Error::Startup(startup::Error::Invalid)),
        }
    }
}

impl<B: OsStore> Runtime<B> {
    /// Reopen existing journals, retaining the already-held F01 lease.
    /// Missing anchors must not trigger first-install provisioning.
    pub async fn reopen(
        instance: Instance,
        installation: Hash,
        witness: Arc<dyn anchor::Store>,
        clock: &impl host::Clock,
        backend: impl FnOnce() -> Result<B, BackendError>,
    ) -> Result<Startup<B>, Error> {
        let (instance, config) = instance
            .attach_credential_host(installation, witness)
            .await
            .map_err(Error::Storage)?;
        let started = config.reopen(clock, backend).await.map_err(Error::Startup)?;
        Ok(Self::classify(instance, installation, started))
    }

    /// Reopen a service when the daemon still holds the original slot.
    /// If there is a pending journal, return the existing Recovery state
    /// and do not clear custody. If idle, the caller must explicitly
    /// distinguish a pre-redemption reservation from a verified closure.
    #[cfg(target_os = "linux")]
    pub async fn reopen_with_git_custody(
        instance: Instance, installation: Hash, witness: Arc<dyn anchor::Store>,
        clock: &impl host::Clock, backend: impl FnOnce() -> Result<B, BackendError>,
        custody: &RetainedGitCustody, grant: &Grant, closed: bool, confirmed: bool,
    ) -> Result<Startup<B>, Error> {
        if installation != custody.installation {
            return Err(Error::Startup(startup::Error::Invalid));
        }
        let (instance, config) = instance.attach_credential_host(installation, witness)
            .await.map_err(Error::Storage)?;
        let mut started = config.reopen(clock, backend).await.map_err(Error::Startup)?;
        if matches!(&started, startup::Started::Suspended(_)) && custody.occupied() {
            if closed {
                started.release_closed_git_slot(&custody.slot, grant, confirmed).await
            } else {
                started.discard_unstarted_git_slot(&custody.slot, grant, confirmed).await
            }.map_err(Error::Startup)?;
        }
        Ok(Self::classify(instance, installation, started))
    }

    /// Explicit first installation; no fallback from failed reopen.
    pub async fn provision(
        instance: Instance,
        installation: Hash,
        witness: Arc<dyn anchor::Store>,
        clock: &impl host::Clock,
        confirmed: bool,
        backend: impl FnOnce() -> Result<B, BackendError>,
    ) -> Result<Startup<B>, Error> {
        let (instance, config) = instance
            .attach_credential_host(installation, witness)
            .await
            .map_err(Error::Storage)?;
        let started = config.provision(clock, confirmed, backend).await.map_err(Error::Startup)?;
        Ok(Self::classify(instance, installation, started))
    }

    fn classify(instance: Arc<Instance>, installation: Hash, started: startup::Started<B>) -> Startup<B> {
        match started {
            startup::Started::Suspended(service) => {
                #[cfg(target_os = "linux")]
                let git_custody = RetainedGitCustody { installation, slot: service.git_custody() };
                Startup::Suspended(Self {
                    service: service.shared(),
                    instance,
                    installation,
                    #[cfg(target_os = "linux")]
                    git_custody,
                })
            }
            startup::Started::Recovery(session) => Startup::Recovery { instance, installation, session },
        }
    }

    /// Trusted supervisors use the same service/registry, never an alternate
    /// broker instance. Do not expose this handle to a remote caller.
    pub fn service(&self) -> Arc<Mutex<host::Service<startup::LeasedStore<B>>>> {
        self.service.clone()
    }

    pub fn installation(&self) -> Hash { self.installation }

    pub fn instance(&self) -> &Instance {
        &self.instance
    }

    /// Retain the same slot beyond the lifetime of this service. The
    /// daemon must keep this clone when replacing a Runtime.
    #[cfg(target_os = "linux")]
    pub fn retained_git_custody(&self) -> RetainedGitCustody {
        self.git_custody.clone()
    }

    /// Complete a reservation abandoned before redemption, while still
    /// owning the live F01 instance and both journals.
    #[cfg(target_os = "linux")]
    pub async fn discard_unstarted_git(&self, grant: &Grant, confirmed: bool)
        -> Result<(), host::Error> {
        self.service.lock().await.discard_unstarted_git(grant, confirmed).await
    }

    #[cfg(target_os = "linux")]
    pub async fn plan_unregistered_git_recovery(&self, grant: &Grant)
        -> Result<host::UnregisteredGitRecoveryPlan, host::Error> {
        self.service.lock().await.plan_unregistered_git_recovery(grant).await
    }

    #[cfg(target_os = "linux")]
    pub async fn reconcile_unregistered_git(&self, clock: &impl host::Clock,
        plan: host::UnregisteredGitRecoveryPlan, evidence: EvidenceId, confirmed: bool,
        boundary: &mut impl Boundary,
    ) -> Result<(), host::Error> {
        let mut service = self.service.lock().await;
        let now = clock.now_ms()?;
        service.reconcile_unregistered_git(now, plan, evidence, confirmed, boundary).await
    }

    /// Trusted local recovery only, under the canonical F01 lease.
    pub async fn plan_registered_recovery(&self, clock: &impl host::Clock)
        -> Result<host::RegisteredRecoveryPlan, host::Error> {
        let mut service = self.service.lock().await;
        let now = clock.now_ms()?;
        service.plan_registered_recovery(now).await
    }

    pub async fn reconcile_registered(&self, clock: &impl host::Clock,
        plan: host::RegisteredRecoveryPlan, evidence: EvidenceId, confirmed: bool,
        effects_resolved: bool, zero_additional_cost: bool) -> Result<(), host::Error> {
        let mut service = self.service.lock().await;
        if service.available() {
            return Err(host::Error::Recovery);
        }
        let now = clock.now_ms()?;
        service.reconcile_registered(now, plan, evidence, confirmed,
            effects_resolved, zero_additional_cost).await
    }

    /// The daemon shutdown coordinator owns the watch sender. Await this
    /// future to completion; never abort it during a durable write. A pending
    /// dispatch is NOT evidence of clean shutdown. Keep this runtime/lease
    /// until trusted supervisors have provided reconciliation evidence.
    pub async fn maintain_until_shutdown(
        &mut self,
        clock: &impl host::Clock,
        schedule: host::Schedule,
        shutdown: watch::Receiver<bool>,
    ) -> Result<Shutdown, host::Error> {
        host::maintain_registered(self.service.clone(), clock, schedule, shutdown).await?;
        let mut service = self.service.lock().await;
        Ok(if service.shutdown_ready().await? {
            Shutdown::Suspended
        } else {
            Shutdown::ReconciliationRequired
        })
    }
}

#[cfg(feature = "credential-linux")]
impl Runtime<ai_provider_gateway::credential_vault::linux_store::LinuxStore> {
    /// Explicit local operator startup only. The same F01 instance owns
    /// both journals throughout the lifetime of the concrete OS adapter.
    pub async fn linux(
        instance: Instance,
        installation: Hash,
        witness_collection: &str,
        vault_collection: &str,
        boundary_confirmed: bool,
        provision: bool,
        clock: &impl host::Clock,
    ) -> Result<Startup<ai_provider_gateway::credential_vault::linux_store::LinuxStore>, Error> {
        let (instance, config) = instance.attach_linux_credential_host(
            installation, witness_collection, vault_collection, boundary_confirmed,
        ).await.map_err(Error::Storage)?;
        let started = if provision {
            config.provision_linux(clock, boundary_confirmed, vault_collection, boundary_confirmed).await
        } else {
            config.reopen_linux(clock, vault_collection, boundary_confirmed).await
        }.map_err(Error::Startup)?;
        Ok(Self::classify(instance, installation, started))
    }
}
