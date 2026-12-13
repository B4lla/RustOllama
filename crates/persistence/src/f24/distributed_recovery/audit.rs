//! Joint SQL/F20 startup audit, using only existing owner/catalog and run
//! store records. No authenticated physical absence is inferred.
use super::*;
use ai_runtime_llamacpp::rpc_store::{RecoveryTarget, f24::inventory::Attempt};
use std::collections::{BTreeMap, BTreeSet};

const MAX_UNRESOLVED: usize = 512;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Audit {
    pub metadata: super::super::Recovery,
    pub physical_attempts: usize,
    pub bound_pending: usize,
    pub bound_released: usize,
    pub missing_binding: usize,
    pub orphan_pending: usize,
    pub unknown_scope: usize,
    pub other_pending: usize,
    pub other_trials: usize,
}
impl Audit {
    /// Diagnostic only. Even a clean result cannot replace the physical host,
    /// F21 ledger, current settings or global admission authority.
    pub fn records_clear(&self) -> bool {
        self.metadata.metadata_clear() && self.bound_pending == 0
            && self.bound_released == 0 && self.missing_binding == 0
            && self.orphan_pending == 0 && self.unknown_scope == 0
            && self.other_pending == 0 && self.other_trials == 0
    }
}

fn classify(metadata: super::super::Recovery, scopes: &BTreeSet<Digest>,
    records: &[trial::Record], attempts: &[Attempt], boot: Digest) -> Result<Audit, Error>
{
    let mut audit = Audit { metadata, physical_attempts: attempts.len(), bound_pending: 0,
        bound_released: 0, missing_binding: 0, orphan_pending: 0, unknown_scope: 0,
        other_pending: 0, other_trials: 0 };
    let mut by_reservation = BTreeMap::new();
    for record in records {
        if record.plan.boot == boot || !scopes.contains(&record.plan.scope)
            || record.plan.digest()? != record.reservation
            || by_reservation.insert(record.reservation, record).is_some()
        { return Err(Error::Binding); }
    }
    for attempt in attempts {
        let pending = attempt.target != RecoveryTarget::Released;
        if let Some(c) = &attempt.correlation {
            if !scopes.contains(&c.manifest.key.scope) {
                audit.unknown_scope += 1;
            }
            match by_reservation.remove(&c.reservation) {
                Some(record) => {
                    let key = recovery_key(record, record.plan.scope, boot, c.reservation)?;
                    if !key.matches(c) { return Err(Error::Binding); }
                    if pending { audit.bound_pending += 1; }
                    else { audit.bound_released += 1; }
                }
                None if pending => audit.orphan_pending += 1,
                None => {} // released historical run, not a new authorization
            }
        } else if pending {
            audit.other_pending += 1;
        }
    }
    for record in by_reservation.into_values() {
        if record.plan.route()? == trial::Route::Experimental(Kind::Layer) {
            audit.missing_binding += 1;
        } else {
            audit.other_trials += 1;
        }
    }
    Ok(audit)
}

impl Instance {
    /// Live, read-only barrier for a new host operation. Never runs startup
    /// quarantine or accepts a previous audit as a launch permission.
    /// If SQL is not quiescent, the caller must use explicit recovery.
    pub async fn audit_f24_distributed_live(&self, uid: u32, boot: Digest)
        -> Result<Audit, Error>
    {
        let metadata = self.inspect_f24_metadata(uid, boot).await?;
        if !metadata.metadata_clear() {
            return Err(Error::Unconfirmed);
        }
        self.audit_f24_inventory(uid, boot, metadata).await
    }

    /// Derive a live project only after a fresh SQL/F20 audit. This merely
    /// checks durable records, never supplies physical absence, lease,
    /// permission or ledger authority. The host must still hold its gate.
    pub async fn f24_live_project(
        &mut self, uid: u32, project: &ai_domain::ProjectId, boot: Digest,
    ) -> Result<super::super::Project<'_>, Error> {
        let audit = self.audit_f24_distributed_live(uid, boot).await?;
        if !audit.records_clear() { return Err(Error::Unconfirmed); }
        Ok(self.f24_project(uid, project, boot).await?)
    }

    /// Startup under the instance lease. Quarantine SQL metadata with the
    /// existing recovery operation, then inventory all owned (also retired)
    /// scopes and all F20 attempts under the global F20 lock. No process or
    /// accounting effects; on any corruption return error and keep disabled.
    pub async fn audit_f24_distributed_startup(&mut self, uid: u32, boot: Digest)
        -> Result<Audit, Error>
    {
        let metadata = self.recover_f24_metadata(uid, boot).await?;
        self.audit_f24_inventory(uid, boot, metadata).await
    }

    async fn audit_f24_inventory(&self, uid: u32, boot: Digest,
        metadata: super::super::Recovery) -> Result<Audit, Error>
    {
        if metadata.unresolved_trials > MAX_UNRESOLVED {
            return Err(Error::Metadata(MetadataError::Limit));
        }
        let owner = self.f24_owner(uid).await?;
        let rows: Vec<Vec<u8>> = sqlx::query_scalar(
            "SELECT scope FROM f24_scope_bindings WHERE owner_id=? ORDER BY scope LIMIT ?"
        ).bind(owner.as_str()).bind((super::super::MAX_SCOPES + 1) as i64)
            .fetch_all(&self.pool).await.map_err(MetadataError::from)?;
        if rows.len() != metadata.scopes {
            return Err(Error::Binding);
        }
        let mut scopes = BTreeSet::new();
        let mut records = Vec::new();
        for row in rows {
            let scope: Digest = row.try_into().map_err(|_| Error::Binding)?;
            if !scopes.insert(scope) { return Err(Error::Binding); }
            let journal = trial::Journal::new(self.pool.clone(), scope, boot)?;
            let found = journal.unresolved().await?;
            if found.len() > MAX_UNRESOLVED.saturating_sub(records.len()) {
                return Err(Error::Metadata(MetadataError::Limit));
            }
            records.extend(found);
        }
        if records.len() != metadata.unresolved_trials { return Err(Error::Binding); }
        let store = RunStore::open_existing_for_audit(self.instance_directory())?;
        let attempts = match store.as_ref() {
            Some(store) => store.f24_inventory()?,
            None => Vec::new(),
        };
        // Keep the F20 lock during classification. This snapshot is NOT a
        // live permit; callers must recheck under their admission lock.
        let result = classify(metadata, &scopes, &records, &attempts, boot);
        drop(store);
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn empty_owned_instance_is_diagnostic_only_and_does_not_create_run_store()
        -> Result<(), Box<dyn std::error::Error>>
    {
        let (dir, mut db, _, _, project) = super::super::super::tests::fixture(true).await?;
        let handle = db.f24_project(42, &project, [1; 32]).await?;
        drop(handle);
        let audit = db.audit_f24_distributed_startup(42, [2; 32]).await
            .map_err(|e| format!("{e:?}"))?;
        assert!(audit.records_clear());
        assert_eq!(audit.physical_attempts, 0);
        let live = db.audit_f24_distributed_live(42, [2; 32]).await
            .map_err(|e| format!("{e:?}"))?;
        assert_eq!(live, audit);
        let handle = db.f24_live_project(42, &project, [2; 32]).await
            .map_err(|e| format!("{e:?}"))?;
        drop(handle);
        assert!(matches!(db.f24_live_project(43, &project, [2; 32]).await,
            Err(Error::Metadata(MetadataError::Owner))));
        assert!(!dir.path().join("rpc-runs").exists());
        assert!(matches!(db.audit_f24_distributed_startup(43, [2; 32]).await,
            Err(Error::Metadata(MetadataError::Owner))));
        db.close().await;
        Ok(())
    }
}
