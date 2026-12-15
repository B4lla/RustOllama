//! Bridge reviewed marketplace change to PR #1's authoritative extension
//! installation/revision/activation journal. No second database or vault.
//! A host adapter persists first; receipt cannot be fabricated from cache.
use crate::{
    Decision, Policy, Request, Scope,
    marketplace_catalog::{Change, Channel, Entry, Installed, Operation, entry_digest},
};
use sha2::{Digest, Sha256};
pub type Hash = [u8; 32];
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Stale,
    Denied,
    Missing,
    Conflict,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Head {
    pub installation: String,
    pub revision: u64,
    pub activation: u64,
    pub active: Option<Version>,
    pub retired: bool,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Version {
    pub revision: u64,
    pub installed: Installed,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JournalStep {
    pub installation: String,
    pub operation: Operation,
    pub expected_revision: u64,
    pub expected_activation: u64,
    pub previous: Option<Version>,
    pub next: Option<Installed>,
    pub target_revision: Option<u64>,
    pub manifest_ref: String,
    pub permissions: Hash,
    pub review_ref: String,
    pub fingerprint: Hash,
}
pub struct Plan {
    scope: Scope,
    step: JournalStep,
    prior: Option<Head>,
    entry: Option<Entry>,
    change_fingerprint: Hash,
    signed_evidence: Option<Hash>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Committed {
    pub step: Hash,
    pub head: Head,
    pub evidence: Hash,
    pub accounts_revoked: bool,
}
fn field(h: &mut Sha256, b: &[u8]) {
    h.update((b.len() as u64).to_le_bytes());
    h.update(b);
}
fn installed(h: &mut Sha256, i: &Installed) {
    field(h, i.key.id.as_bytes());
    field(h, i.key.version.as_bytes());
    h.update(i.digest);
    h.update(i.manifest);
}
impl Plan {
    /// Host supplies actual live extension head and rollback history, CAS
    /// manifest ref, permission digest and review id. No execution here.
    pub fn prepare(
        scope: &Scope,
        change: &Change,
        head: Option<Head>,
        rollback: Option<Version>,
        manifest_ref: &str,
        permissions: Hash,
        review_ref: &str,
        artifact_verified: bool,
    ) -> Result<Self, Error> {
        if change.request().scope != *scope
            || permissions == [0; 32]
            || !crate::marketplace_catalog::part(review_ref)
        {
            return Err(Error::Denied);
        }
        let id = change
            .previous()
            .or(change.next())
            .ok_or(Error::Invalid)?
            .key
            .id
            .clone();
        if head.as_ref().is_some_and(|h| {
            h.installation != id
                || h.retired
                || h.active
                    .as_ref()
                    .is_some_and(|v| v.revision == 0 || v.revision > h.revision)
        }) {
            return Err(Error::Stale);
        }
        if head
            .as_ref()
            .and_then(|h| h.active.as_ref())
            .map(|v| &v.installed)
            != change.previous()
        {
            return Err(Error::Conflict);
        }
        let revision = head.as_ref().map_or(0, |h| h.revision);
        let activation = head.as_ref().map_or(0, |h| h.activation);
        let target_revision = match change.operation() {
            Operation::Install if head.is_none() => Some(1),
            Operation::Update if head.is_some() => {
                Some(revision.checked_add(1).ok_or(Error::Invalid)?)
            }
            Operation::Rollback => {
                let v = rollback.ok_or(Error::Missing)?;
                if v.revision == 0 || v.revision > revision || Some(&v.installed) != change.next() {
                    return Err(Error::Conflict);
                }
                Some(v.revision)
            }
            Operation::Remove if head.is_some() => None,
            _ => return Err(Error::Conflict),
        };
        let entry = change.entry().cloned();
        if let Some(e) = &entry {
            if !crate::marketplace_catalog::part(manifest_ref)
                || entry_digest(e).map_err(|_| Error::Invalid)?
                    != change.next().ok_or(Error::Invalid)?.digest
                || (e.channel == Channel::LocalStdio && !artifact_verified)
            {
                return Err(Error::Denied);
            }
        } else if !manifest_ref.is_empty() {
            return Err(Error::Invalid);
        }
        let mut h = Sha256::new();
        h.update(b"f17-install-journal-v1");
        h.update(change.request().fingerprint);
        field(&mut h, id.as_bytes());
        h.update(revision.to_le_bytes());
        h.update(activation.to_le_bytes());
        if let Some(v) = target_revision {
            h.update([1]);
            h.update(v.to_le_bytes());
        } else {
            h.update([0]);
        }
        if let Some(i) = change.next() {
            installed(&mut h, i);
        }
        field(&mut h, manifest_ref.as_bytes());
        h.update(permissions);
        field(&mut h, review_ref.as_bytes());
        let step = JournalStep {
            installation: id,
            operation: change.operation(),
            expected_revision: revision,
            expected_activation: activation,
            previous: head.as_ref().and_then(|h| h.active.clone()),
            next: change.next().cloned(),
            target_revision,
            manifest_ref: manifest_ref.into(),
            permissions,
            review_ref: review_ref.into(),
            fingerprint: h.finalize().into(),
        };
        Ok(Self {
            scope: scope.clone(),
            step,
            prior: head,
            entry,
            change_fingerprint: change.request().fingerprint,
            signed_evidence: None,
        })
    }
    /// Stronger own-package path: revalidate signature trust revision and
    /// staged bytes, bind signed permissions and evidence into journal intent.
    /// Legacy bool-based laboratory prepare does not provide this guarantee.
    #[cfg(feature = "signed-package-lab")]
    pub fn prepare_signed(
        scope: &Scope,
        change: &Change,
        head: Option<Head>,
        rollback: Option<Version>,
        manifest_ref: &str,
        permissions: Hash,
        review_ref: &str,
        artifact: &crate::signed_package::InstalledArtifact,
        trust: &crate::signed_package::TrustBook,
        now: u64,
        cancelled: impl FnMut() -> bool,
    ) -> Result<Self, Error> {
        let entry = change.entry().ok_or(Error::Missing)?;
        if entry.channel != Channel::LocalStdio || artifact.manifest().permissions != permissions {
            return Err(Error::Denied);
        }
        artifact
            .verify(trust, scope, entry, now, cancelled)
            .map_err(|_| Error::Denied)?;
        let mut plan = Self::prepare(
            scope,
            change,
            head,
            rollback,
            manifest_ref,
            permissions,
            review_ref,
            true,
        )?;
        let mut h = Sha256::new();
        h.update(b"f17-signed-install-journal-v1");
        h.update(plan.step.fingerprint);
        h.update(artifact.evidence());
        plan.step.fingerprint = h.finalize().into();
        plan.signed_evidence = Some(artifact.evidence());
        Ok(plan)
    }
    /// Authorize the exact journal intent immediately before persistence.
    /// The caller still needs authenticated scope, current head CAS and a
    /// transaction including account revocation. No proof of a DB commit here.
    pub fn authorize_commit(
        &self,
        scope: &Scope,
        policy: &Policy,
        approval: crate::Approval,
        now: u64,
    ) -> Result<(), Error> {
        let request = journal_request(scope, self)?;
        require_review(&request, policy, approval, now)
    }
    /// Match the exact catalog change before any physical stage.
    pub fn matches_change(&self, scope:&Scope, change:&Change)->bool{
        &self.scope==scope && &change.request().scope==scope
            && self.change_fingerprint==change.request().fingerprint
            && self.step.operation==change.operation()
            && self.step.next.as_ref()==change.next()
            && self.step.previous.as_ref().map(|v|&v.installed)==change.previous()
            && self.entry.as_ref()==change.entry()
    }
    pub fn step(&self) -> &JournalStep {
        &self.step
    }
    pub fn entry(&self) -> Option<&Entry> {
        self.entry.as_ref()
    }
    pub fn prior(&self) -> Option<&Head> {
        self.prior.as_ref()
    }
    /// Validate evidence of completed persistence. On mismatch, no in-memory
    /// activation. Host must reload authoritative state after any failure.
    pub fn confirm(
        self,
        scope: &Scope,
        committed: Committed,
        verified_journal: bool,
    ) -> Result<Receipt, Error> {
        if !verified_journal
            || scope != &self.scope
            || committed.evidence == [0; 32]
            || !committed.accounts_revoked
        {
            return Err(Error::Denied);
        }
        let s = &self.step;
        let h = &committed.head;
        let expected_revision = if matches!(s.operation, Operation::Install | Operation::Update) {
            s.target_revision.ok_or(Error::Invalid)?
        } else {
            s.expected_revision
        };
        if committed.step != s.fingerprint
            || h.installation != s.installation
            || h.revision != expected_revision
            || h.activation != s.expected_activation.checked_add(1).ok_or(Error::Invalid)?
            || h.active.as_ref().map(|v| v.revision) != s.target_revision
            || h.active.as_ref().map(|v| &v.installed) != s.next.as_ref()
            || h.retired != (s.operation == Operation::Remove)
        {
            return Err(Error::Stale);
        }
        Ok(Receipt {
            scope: self.scope,
            step: self.step,
            head: committed.head,
            evidence: committed.evidence,
            change_fingerprint: self.change_fingerprint,
            signed_evidence: self.signed_evidence,
        })
    }
}
pub struct Receipt {
    scope: Scope,
    step: JournalStep,
    head: Head,
    evidence: Hash,
    change_fingerprint: Hash,
    #[cfg_attr(not(feature = "signed-package-lab"), allow(dead_code))]
    signed_evidence: Option<Hash>,
}
impl Receipt {
    pub fn head(&self) -> &Head {
        &self.head
    }
    pub fn evidence(&self) -> Hash {
        self.evidence
    }
    #[cfg(feature = "signed-package-lab")]
    pub fn validates_signed(
        &self,
        scope: &Scope,
        change: &Change,
        evidence: Hash,
        permissions: Hash,
    ) -> bool {
        self.validates(scope, change)
            && self.signed_evidence == Some(evidence)
            && self.step.permissions == permissions
    }
    pub fn validates(&self, scope: &Scope, change: &Change) -> bool {
        &self.scope == scope
            && self.change_fingerprint == change.request().fingerprint
            && self.step.operation == change.operation()
            && self.step.next.as_ref() == change.next()
            && self.step.previous.as_ref().map(|v| &v.installed) == change.previous()
    }
}
/// Before persistence host must consume a distinct exact review, not
/// reuse the catalog approval. The resulting permit is only a journal intent.
pub fn journal_request(scope: &Scope, plan: &Plan) -> Result<Request, Error> {
    if &plan.scope != scope {
        return Err(Error::Denied);
    }
    Ok(Request {
        scope: scope.clone(),
        action: if plan.step.operation == Operation::Remove {
            crate::Action::Delete
        } else {
            crate::Action::Install
        },
        fingerprint: plan.step.fingerprint,
    })
}
pub fn require_review(
    request: &Request,
    policy: &Policy,
    approval: crate::Approval,
    now: u64,
) -> Result<(), Error> {
    if policy.decide(request) != Decision::Ask {
        return Err(Error::Denied);
    }
    if !policy
        .authorize(request, Some(approval), now)
        .map_err(|_| Error::Denied)?
        .matches(request, now)
    {
        return Err(Error::Denied);
    }
    Ok(())
}
