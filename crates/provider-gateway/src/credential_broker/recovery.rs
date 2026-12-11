//! Offline, authenticated principal recovery. No dispatch, replay, secret
//! read, physical deletion or automatic reactivation. Requires the same
//! exclusive F01 lease as the normal host service and both external anchors.
//! Evidence booleans are trusted operator/supervisor attestations, not
//! proofs generated here. Never expose this interface directly to IPC.
use super::{
    AccountKey, Hash, Service, host,
    journal::{DurableBroker, JournalError},
};
use crate::credential_vault::{
    OsStore, Purpose, Slot,
    journal::{DurableVault, IntentKind},
};
use ai_domain::{EvidenceId, JobId};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Effect {
    pub epoch: Hash,
    pub grant_id: u64,
    pub node: Hash,
    pub job: JobId,
    pub locator: Hash,
    pub generation: u64,
    pub account: AccountKey,
    pub service: Service,
    pub vault_use: bool,
}
impl Effect {
    fn matches_slot(&self, slot: &Slot) -> bool {
        self.locator == slot.locator
            && self.generation == slot.generation
            && self.account == slot.account
            && matches!(
                (self.service, slot.purpose),
                (Service::Git, Purpose::Git)
                    | (Service::Connector, Purpose::Connector)
                    | (Service::NativeProvider, Purpose::NativeProvider)
            )
    }
    fn needs_zero_cost(&self) -> bool {
        matches!(self.service, Service::NativeProvider | Service::Connector)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Intent {
    pub kind: IntentKind,
    pub slot: Slot,
}

/// Exact revision-bound recovery review; no nonce or raw output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    pub authority_revision: u64,
    pub vault_revision: u64,
    pub effect: Option<Effect>,
    pub intent: Option<Intent>,
    pub interrupted_slot: Option<Slot>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Approval {
    pub plan: Plan,
    pub evidence: EvidenceId,
    pub confirmed: bool,
    pub effects_stopped: bool,
    pub locator_owned: bool,
    pub zero_additional_cost: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Authority(JournalError),
    Vault,
    Unanchored,
    NoRecovery,
    Mismatch,
    Evidence,
    Host,
}
impl From<JournalError> for Error {
    fn from(e: JournalError) -> Self {
        Self::Authority(e)
    }
}

pub struct Session<B> {
    broker: DurableBroker,
    vault: DurableVault<B>,
}
impl<B: OsStore> Session<B> {
    pub fn new(broker: DurableBroker, vault: DurableVault<B>) -> Result<Self, Error> {
        if !broker.anchored() || !vault.anchored() {
            return Err(Error::Unanchored);
        }
        broker.check_pair(&vault)?;
        if !broker.recovery_required() && vault.pending().is_none() {
            return Err(Error::NoRecovery);
        }
        if broker.dispatch_held() && !broker.recovery_required() {
            return Err(Error::Mismatch);
        }
        Ok(Self { broker, vault })
    }

    pub async fn plan(&self) -> Result<Plan, Error> {
        self.broker.verify_current().await?;
        self.vault
            .verify_current()
            .await
            .map_err(|_| Error::Vault)?;
        let effect = self.broker.recovered_effect();
        if self.broker.recovery_required() && effect.is_none() {
            return Err(Error::Mismatch);
        }
        let intent = self.vault.recovered_intent().map_err(|_| Error::Vault)?;
        let interrupted_slot = match (&effect, &intent) {
            (Some(effect), Some(intent)) => {
                if !effect.vault_use
                    || intent.kind != IntentKind::Use
                    || !effect.matches_slot(&intent.slot)
                {
                    return Err(Error::Mismatch);
                }
                None
            }
            (Some(effect), None) if effect.vault_use => {
                let slot = self
                    .vault
                    .slot_for_locator(effect.locator)
                    .ok_or(Error::Mismatch)?;
                if !effect.matches_slot(&slot) {
                    return Err(Error::Mismatch);
                }
                Some(slot)
            }
            (None, Some(intent)) if intent.kind == IntentKind::Use => {
                // In the composed service the authority hold is committed
                // before Use and cleared after Use. An orphan is not normal.
                return Err(Error::Mismatch);
            }
            _ => None,
        };
        Ok(Plan {
            authority_revision: self.broker.revision(),
            vault_revision: self.vault.revision(),
            effect,
            intent,
            interrupted_slot,
        })
    }

    /// Consume the session on any outcome. If a durable step fails, the
    /// operator must reopen and obtain a fresh plan/evidence; no retry.
    /// Authority suspension and tombstones precede vault quarantine.
    pub async fn reconcile(
        mut self,
        now: u64,
        approval: Approval,
    ) -> Result<host::Service<B>, Error> {
        let plan = self.plan().await?;
        if plan != approval.plan {
            return Err(Error::Mismatch);
        }
        let needs_ownership = plan.intent.is_some() || plan.interrupted_slot.is_some();
        let needs_zero_cost = plan.effect.as_ref().is_some_and(Effect::needs_zero_cost)
            || plan.intent.as_ref().is_some_and(|i| {
                matches!(i.slot.purpose, Purpose::NativeProvider | Purpose::Connector)
            });
        if !approval.confirmed
            || !approval.effects_stopped
            || (needs_ownership && !approval.locator_owned)
            || (needs_zero_cost && !approval.zero_additional_cost)
            || !self.broker.recovery_evidence_available(&approval.evidence)
            || !self.vault.recovery_evidence_available(&approval.evidence)
        {
            return Err(Error::Evidence);
        }
        self.broker.set_available(now, false, false).await?;
        let locator = plan
            .effect
            .as_ref()
            .map(|e| e.locator)
            .or_else(|| plan.intent.as_ref().map(|i| i.slot.locator))
            .ok_or(Error::NoRecovery)?;
        if !self.broker.locator_revoked(locator) {
            self.broker.revoke_credential(now, locator).await?;
        }
        if plan.intent.is_some() {
            self.vault
                .quarantine_recovered(
                    now,
                    approval.evidence.clone(),
                    true,
                    true,
                    approval.locator_owned,
                    approval.zero_additional_cost,
                )
                .await
                .map_err(|_| Error::Vault)?;
        } else if let Some(slot) = &plan.interrupted_slot {
            self.vault
                .quarantine_interrupted_slot(now, slot, approval.evidence.clone())
                .await
                .map_err(|_| Error::Vault)?;
        }
        if plan.effect.is_some() {
            self.broker
                .reconcile_recovered(
                    now,
                    approval.evidence,
                    true,
                    true,
                    true,
                    approval.zero_additional_cost,
                )
                .await?;
        }
        // Explicit re-enable is a separate authenticated management action.
        host::Service::new(self.broker, self.vault).map_err(|_| Error::Host)
    }
}
