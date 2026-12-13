//! F24 bridge over the existing Instance-owned pool and directory lease.
//! Only a trusted in-process host may supply the independently obtained UID.
//! No schema creation, raw pool exposure, CAS replacement or runtime launch.
use crate::Instance;
use ai_domain::{OwnerId, ProjectId, WorkspaceId};
use ai_performance::{
    experiments::campaign::{State, adapter, backend, codec, integration, runner, sqlite, trial},
    transport::Digest,
};
use sha2::{Digest as _, Sha256};
use std::{
    collections::BTreeSet,
    marker::PhantomData,
    ops::{Deref, DerefMut},
};

#[cfg(all(unix, feature = "f24-distributed-recovery"))]
pub mod distributed_recovery;
#[cfg(all(target_os = "linux", feature = "f24-distributed-recovery"))]
pub mod layer_loop;
#[cfg(all(target_os = "linux", feature = "f24-distributed-recovery"))]
pub mod quality_export;

const MAX_SCOPES: usize = 512;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Owner,
    Scope,
    Invalid,
    SchemaUnavailable,
    Corrupt,
    Limit,
    Storage,
    Admission(sqlite::Error),
    Trial(trial::Error),
    Backend(backend::Error),
    Finalize(trial::evidence::FinalizeError),
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "F24 metadata unavailable: {self:?}")
    }
}
impl std::error::Error for Error {}
impl From<sqlx::Error> for Error {
    fn from(_: sqlx::Error) -> Self {
        Self::Storage
    }
}
impl From<sqlite::Error> for Error {
    fn from(e: sqlite::Error) -> Self {
        Self::Admission(e)
    }
}
impl From<trial::Error> for Error {
    fn from(e: trial::Error) -> Self {
        Self::Trial(e)
    }
}
impl From<backend::Error> for Error {
    fn from(e: backend::Error) -> Self {
        Self::Backend(e)
    }
}

/// Canonical nonsecret identity, NOT a bearer token. Derived only after
/// the host verifies ownership; the length prefix prevents concatenation aliases.
pub fn project_scope(owner: &OwnerId, workspace: &WorkspaceId, project: &ProjectId) -> Digest {
    let mut h = Sha256::new();
    h.update(b"rustollama/f24/project-scope/v1\0");
    for id in [owner.as_str(), workspace.as_str(), project.as_str()] {
        h.update((id.len() as u64).to_le_bytes());
        h.update(id.as_bytes());
    }
    h.finalize().into()
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Recovery {
    pub scopes: usize,
    pub unresolved_admissions: usize,
    pub legacy_admissions: usize,
    pub unresolved_trials: usize,
}
impl Recovery {
    /// Metadata only. The physical supervisor must also reconcile processes,
    /// node leases and the shared F21 ledger before any new admission.
    pub fn metadata_clear(self) -> bool {
        self.unresolved_admissions == 0 && self.unresolved_trials == 0
    }
}
fn present(d: Digest) -> bool {
    d != [0; 32]
}
/// Read-only identity of an owned, already-bound project. The digest is
/// the F24 scope; the typed identifiers select the existing F03 CAS scope.
/// This is not a bearer grant: the host must still enforce live authority.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CasScope {
    owner: OwnerId,
    workspace: WorkspaceId,
    project: ProjectId,
    scope: Digest,
}
impl CasScope {
    pub fn owner(&self) -> &OwnerId { &self.owner }
    pub fn workspace(&self) -> &WorkspaceId { &self.workspace }
    pub fn project(&self) -> &ProjectId { &self.project }
    pub fn digest(&self) -> Digest { self.scope }
}

impl Instance {
    /// Resolve CAS identity from the authoritative catalog, never from a
    /// model/IPC-supplied digest. Retired projects are read/recovery only.
    pub async fn f24_cas_scope(&self, uid: u32, project: &ProjectId) -> Result<CasScope, Error> {
        self.f24_schema().await?;
        let scope = self.f24_scope(uid, project, false).await?;
        let owner = self.f24_owner(uid).await?;
        let workspace: String = sqlx::query_scalar(
            "SELECT workspace_id FROM f24_scope_bindings WHERE scope=? AND owner_id=? AND project_id=?"
        ).bind(scope.as_slice()).bind(owner.as_str()).bind(project.as_str())
            .fetch_one(&self.pool).await?;
        let workspace = WorkspaceId::parse(&workspace).map_err(|_| Error::Corrupt)?;
        if project_scope(&owner, &workspace, project) != scope { return Err(Error::Corrupt); }
        Ok(CasScope { owner, workspace, project: project.clone(), scope })
    }
    async fn f24_schema(&self) -> Result<(), Error> {
        let count:i64=sqlx::query_scalar(
            "SELECT count(*) FROM sqlite_master WHERE type='table' AND name IN ('f24_journal_heads','f24_journal_events','f24_settings','f24_trial_steps','f24_scope_bindings')")
            .fetch_one(&self.pool).await?;
        match count {
            0 => Err(Error::SchemaUnavailable),
            5 => Ok(()),
            _ => Err(Error::Corrupt),
        }
    }
    async fn f24_owner(&self, uid: u32) -> Result<OwnerId, Error> {
        let owner: Option<String> = sqlx::query_scalar(
            "SELECT owner_id FROM local_owner WHERE singleton=1 AND linux_uid=?",
        )
        .bind(i64::from(uid))
        .fetch_optional(&self.pool)
        .await?;
        OwnerId::parse(&owner.ok_or(Error::Owner)?).map_err(|_| Error::Corrupt)
    }
    async fn f24_scope(
        &self,
        uid: u32,
        project: &ProjectId,
        require_live: bool,
    ) -> Result<Digest, Error> {
        let owner = self.f24_owner(uid).await?;
        let row: Option<(String, bool, bool)> = sqlx::query_as(
            "SELECT p.workspace_id,p.retired,w.retired FROM owner_project p JOIN owner_workspace w
             ON p.owner_id=w.owner_id AND p.workspace_id=w.workspace_id
             WHERE p.owner_id=? AND p.project_id=?",
        )
        .bind(owner.as_str())
        .bind(project.as_str())
        .fetch_optional(&self.pool)
        .await?;
        let (workspace, retired, parent_retired) = row.ok_or(Error::Scope)?;
        if require_live && (retired || parent_retired) {
            return Err(Error::Scope);
        }
        let workspace = WorkspaceId::parse(&workspace).map_err(|_| Error::Corrupt)?;
        let scope = project_scope(&owner, &workspace, project);
        // Existing bindings are verified before using them. Retired scopes
        // remain available only for explicit physical cleanup.
        let binding: Option<(Vec<u8>, String)> = sqlx::query_as(
            "SELECT scope,workspace_id FROM f24_scope_bindings WHERE owner_id=? AND project_id=?",
        )
        .bind(owner.as_str())
        .bind(project.as_str())
        .fetch_optional(&self.pool)
        .await?;
        match binding {
            Some((stored, w))
                if stored.as_slice() == scope.as_slice() && w == workspace.as_str() =>
            {
                Ok(scope)
            }
            Some(_) => Err(Error::Corrupt),
            None if require_live => {
                let n=sqlx::query("INSERT INTO f24_scope_bindings(scope,owner_id,workspace_id,project_id) VALUES(?,?,?,?)")
                    .bind(scope.as_slice()).bind(owner.as_str()).bind(workspace.as_str()).bind(project.as_str())
                    .execute(&self.pool).await?.rows_affected();
                if n != 1 {
                    return Err(Error::Corrupt);
                }
                Ok(scope)
            }
            None => Err(Error::Scope),
        }
    }
    /// Explicit startup recovery under the existing exclusive instance lease.
    /// Check every stored scope against the authoritative local catalog,
    /// including retired projects; reject orphan scopes, partial schema and
    /// bounded-scan overflow. Never clear a physical reservation here.
    pub async fn recover_f24_metadata(
        &mut self,
        uid: u32,
        boot: Digest,
    ) -> Result<Recovery, Error> {
        self.scan_f24_metadata(uid, boot, true).await
    }

    /// Inspect every owned scope in a live session, including retired ones.
    /// No quarantine, writes, schema creation or physical authorization.
    pub async fn inspect_f24_metadata(&self, uid: u32, boot: Digest) -> Result<Recovery, Error> {
        self.scan_f24_metadata(uid, boot, false).await
    }

    async fn scan_f24_metadata(&self, uid: u32, boot: Digest, startup: bool)
        -> Result<Recovery, Error>
    {
        if !present(boot) {
            return Err(Error::Invalid);
        }
        self.f24_schema().await?;
        let owner = self.f24_owner(uid).await?;
        let rows: Vec<(
            Vec<u8>,
            String,
            String,
            String,
            Option<String>,
            Option<String>,
        )> = sqlx::query_as(
            "SELECT b.scope,b.owner_id,b.workspace_id,b.project_id,p.workspace_id,w.workspace_id
             FROM f24_scope_bindings b
             LEFT JOIN owner_project p ON p.owner_id=b.owner_id AND p.project_id=b.project_id
             LEFT JOIN owner_workspace w ON w.owner_id=b.owner_id AND w.workspace_id=b.workspace_id
             ORDER BY b.scope LIMIT ?",
        )
        .bind((MAX_SCOPES + 1) as i64)
        .fetch_all(&self.pool)
        .await?;
        if rows.len() > MAX_SCOPES {
            return Err(Error::Limit);
        }
        let mut allowed = BTreeSet::new();
        for (raw, owner_id, workspace, project, actual_workspace, parent) in rows {
            if owner_id != owner.as_str()
                || actual_workspace.as_deref() != Some(workspace.as_str())
                || parent.as_deref() != Some(workspace.as_str())
            {
                return Err(Error::Scope);
            }
            let w = WorkspaceId::parse(&workspace).map_err(|_| Error::Corrupt)?;
            let p = ProjectId::parse(&project).map_err(|_| Error::Corrupt)?;
            let scope: Digest = raw.try_into().map_err(|_| Error::Corrupt)?;
            if project_scope(&owner, &w, &p) != scope || !allowed.insert(scope) {
                return Err(Error::Corrupt);
            }
        }
        let scopes: Vec<Vec<u8>> = sqlx::query_scalar(
            "SELECT scope FROM f24_journal_heads UNION SELECT scope FROM f24_journal_events
             UNION SELECT scope FROM f24_settings UNION SELECT scope FROM f24_trial_steps LIMIT ?",
        )
        .bind((MAX_SCOPES + 1) as i64)
        .fetch_all(&self.pool)
        .await?;
        if scopes.len() > MAX_SCOPES {
            return Err(Error::Limit);
        }
        for raw in scopes {
            let scope: Digest = raw.try_into().map_err(|_| Error::Corrupt)?;
            if !allowed.contains(&scope) {
                return Err(Error::Scope);
            }
        }
        let bound = allowed;
        let mut report = Recovery {
            scopes: bound.len(),
            unresolved_admissions: 0,
            legacy_admissions: 0,
            unresolved_trials: 0,
        };
        // Every scope was checked before performing the first quarantine write.
        for scope in bound {
            let entries = if startup {
                let journal = sqlite::Journal::open(self.pool.clone(), scope).await?;
                journal.entries()?.to_vec()
            } else {
                sqlite::Journal::inspect(&self.pool, scope).await?
            };
            for e in &entries {
                if matches!(e.state, State::Admitted | State::Stopping | State::Unknown) {
                    report.unresolved_admissions = report
                        .unresolved_admissions
                        .checked_add(1)
                        .ok_or(Error::Limit)?;
                    if e.reservation.is_none() {
                        report.legacy_admissions = report
                            .legacy_admissions
                            .checked_add(1)
                            .ok_or(Error::Limit)?;
                    }
                }
            }
            // Validate snapshot integrity. Restored flags are disabled; no
            // settings are re-enabled by startup or by this metadata report.
            let _ = sqlite::load_settings(&self.pool, scope).await?;
            let trials = trial::Journal::new(self.pool.clone(), scope, boot)?;
            let unresolved = if startup {
                trials.quarantine_startup().await?
            } else {
                trials.unresolved().await?
            };
            report.unresolved_trials = report
                .unresolved_trials
                .checked_add(unresolved.len())
                .ok_or(Error::Limit)?;
        }
        Ok(report)
    }
    /// Live project only; new work cannot be opened for retired projects.
    /// The handle borrows the Instance so normal callers cannot accidentally
    /// outlive its directory lease. Physical admission still requires Authority.
    pub async fn f24_project(
        &mut self,
        uid: u32,
        project: &ProjectId,
        boot: Digest,
    ) -> Result<Project<'_>, Error> {
        if !present(boot) {
            return Err(Error::Invalid);
        }
        self.f24_schema().await?;
        let scope = self.f24_scope(uid, project, true).await?;
        Ok(Project {
            instance: self,
            scope,
            boot,
            uid,
            project: project.clone(),
        })
    }
    /// Read-only history for an owned project, including retired projects.
    /// Never converts a historical review into a current permission.
    pub async fn f24_trial_history(
        &self,
        uid: u32,
        project: &ProjectId,
        boot: Digest,
        review: runner::Review,
    ) -> Result<Vec<trial::Record>, Error> {
        self.f24_schema().await?;
        let scope = self.f24_scope(uid, project, false).await?;
        if review.spec.manifest.key.scope != scope {
            return Err(Error::Scope);
        }
        let journal = trial::Journal::new(self.pool.clone(), scope, boot)?;
        Ok(journal.history(review).await?)
    }
    /// Read a complete historical archive using an authenticated scoped
    /// asynchronous store. Never opens a new execution or changes SQL state.
    pub async fn f24_trial_archive(
        &self, uid: u32, project: &ProjectId, boot: Digest, review: runner::Review,
        read: &mut impl trial::evidence::Reader,
    ) -> Result<trial::Archive, Error> {
        self.f24_schema().await?;
        let scope = self.f24_scope(uid, project, false).await?;
        if review.spec.manifest.key.scope != scope { return Err(Error::Scope); }
        let journal = trial::Journal::new(self.pool.clone(), scope, boot)?;
        Ok(journal.archive_stored(review, read).await?)
    }
    /// Explicit cleanup of old trial records, also for retired projects.
    /// Scope is derived from the owner/project catalog, never from the receipt.
    pub async fn reconcile_f24_trial(
        &mut self,
        uid: u32,
        project: &ProjectId,
        boot: Digest,
        record: &trial::Record,
        receipt: Digest,
        authority: &mut impl trial::Authority,
    ) -> Result<(), Error> {
        self.f24_schema().await?;
        let scope = self.f24_scope(uid, project, false).await?;
        if record.plan.scope != scope {
            return Err(Error::Scope);
        }
        let journal = trial::Journal::new(self.pool.clone(), scope, boot)?;
        journal.reconcile_old(record, receipt, authority).await?;
        Ok(())
    }
    pub async fn reconcile_f24_admission(
        &mut self,
        uid: u32,
        project: &ProjectId,
        boot: Digest,
        snapshot: Digest,
        cleanup: backend::Cleanup,
        authority: &mut impl backend::Authority,
    ) -> Result<(), Error> {
        self.f24_schema().await?;
        let scope = self.f24_scope(uid, project, false).await?;
        if cleanup.scope != scope {
            return Err(Error::Scope);
        }
        let journal = sqlite::Journal::open(self.pool.clone(), scope).await?;
        let mut coordinator = backend::Coordinator::new(journal, boot, snapshot)?;
        coordinator.reconcile_reopened(cleanup, authority).await?;
        Ok(())
    }
}
pub struct Project<'a> {
    instance: &'a mut Instance,
    scope: Digest,
    boot: Digest,
    uid: u32,
    project: ProjectId,
}
/// Keep an exclusive borrow of the leased Instance while a coordinator or
/// supervisor uses its internal pool. No raw pool or owned inner extraction.
pub struct Bound<'a, T> {
    inner: T,
    _lease: PhantomData<&'a mut Instance>,
}
impl<T> Deref for Bound<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.inner
    }
}
impl<T> DerefMut for Bound<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        &mut self.inner
    }
}
impl Project<'_> {
    pub fn scope(&self) -> Digest {
        self.scope
    }
    pub async fn settings(
        &self,
    ) -> Result<Option<(codec::SettingsDocument, integration::Settings)>, Error> {
        Ok(sqlite::load_settings(&self.instance.pool, self.scope).await?)
    }
    pub async fn save_settings(
        &mut self,
        expected: u64,
        doc: &codec::SettingsDocument,
    ) -> Result<(), Error> {
        if doc.scope != self.scope {
            return Err(Error::Scope);
        }
        Ok(sqlite::save_settings(&self.instance.pool, self.scope, expected, doc).await?)
    }
    /// Register a completed live-session assessment after dropping the
    /// trial handle. Re-resolve the project owner and retirement state after
    /// opening the quiescent registry; never expose the raw pool or re-run
    /// startup recovery as a side effect of registration.
    pub async fn register_finalized(
        &mut self, result: trial::evidence::Finalized,
        authority: &mut impl trial::Authority,
        clock: &mut impl FnMut() -> u64,
        refresh: &mut impl FnMut() -> Option<trial::PollSnapshot>,
    ) -> Result<(), Error> {
        if result.manifest().key.scope != self.scope {
            return Err(Error::Scope);
        }
        self.instance.f24_schema().await?;
        if self.instance.f24_scope(self.uid, &self.project, true).await? != self.scope {
            return Err(Error::Scope);
        }
        let mut journal = sqlite::Journal::open_quiescent(self.instance.pool.clone(), self.scope).await?;
        if self.instance.f24_scope(self.uid, &self.project, true).await? != self.scope {
            return Err(Error::Scope);
        }
        let report = self.instance.inspect_f24_metadata(self.uid, self.boot).await?;
        if !report.metadata_clear() {
            return Err(Error::Trial(trial::Error::RecoveryRequired));
        }
        result.register(&mut journal, self.boot, authority, clock, refresh)
            .await.map_err(Error::Finalize)
    }

    pub async fn admissions(
        &mut self,
        snapshot: Digest,
    ) -> Result<Bound<'_, backend::Coordinator>, Error> {
        if self.instance.f24_scope(self.uid, &self.project, true).await? != self.scope {
            return Err(Error::Scope);
        }
        if !self.instance.inspect_f24_metadata(self.uid, self.boot).await?.metadata_clear() {
            return Err(Error::Trial(trial::Error::RecoveryRequired));
        }
        let j = sqlite::Journal::open_quiescent(self.instance.pool.clone(), self.scope).await?;
        Ok(Bound {
            inner: backend::Coordinator::new(j, self.boot, snapshot)?,
            _lease: PhantomData,
        })
    }
    pub fn trials<A: adapter::Adapter>(
        &mut self,
        run: runner::Campaign,
        adapter: A,
        approval: Digest,
        snapshot: Digest,
    ) -> Result<Bound<'_, trial::Supervisor<A>>, Error> {
        let j = trial::Journal::new(self.instance.pool.clone(), self.scope, self.boot)?;
        Ok(Bound {
            inner: trial::Supervisor::new(j, run, adapter, approval, snapshot)?,
            _lease: PhantomData,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn d(n: u8) -> Digest {
        [n; 32]
    }
    pub(super) async fn fixture(
        migrate: bool,
    ) -> Result<
        (tempfile::TempDir, Instance, OwnerId, WorkspaceId, ProjectId),
        Box<dyn std::error::Error>,
    > {
        let dir = tempfile::tempdir()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700))?;
        }
        let mut db = Instance::initialize(dir.path()).await?;
        let owner = OwnerId::parse("f24-owner").map_err(|_| "owner")?;
        let workspace = WorkspaceId::parse("f24-workspace").map_err(|_| "workspace")?;
        let project = ProjectId::parse("f24-project").map_err(|_| "project")?;
        db.bind_local_owner(42, &owner).await?;
        db.create_workspace(42, &workspace).await?;
        db.create_project(42, &project, &workspace).await?;
        if migrate {
            sqlx::raw_sql(include_str!("../proposals/f24_owner_schema.sql"))
                .execute(&db.pool)
                .await?;
        }
        Ok((dir, db, owner, workspace, project))
    }
    #[tokio::test]
    async fn missing_migration_does_not_create_schema() -> Result<(), Box<dyn std::error::Error>> {
        let (_dir, mut db, _, _, _) = fixture(false).await?;
        assert_eq!(
            db.recover_f24_metadata(42, d(1)).await,
            Err(Error::SchemaUnavailable)
        );
        let n: i64 =
            sqlx::query_scalar("SELECT count(*) FROM sqlite_master WHERE name LIKE 'f24_%'")
                .fetch_one(&db.pool)
                .await?;
        assert_eq!(n, 0);
        db.close().await;
        Ok(())
    }
    #[tokio::test]
    async fn project_scope_uses_bound_owner_and_real_catalog()
    -> Result<(), Box<dyn std::error::Error>> {
        let (_dir, mut db, owner, workspace, project) = fixture(true).await?;
        assert!(matches!(
            db.f24_project(43, &project, d(1)).await,
            Err(Error::Owner)
        ));
        let wrong = ProjectId::parse("unknown-project").map_err(|_| "project")?;
        assert!(matches!(
            db.f24_project(42, &wrong, d(1)).await,
            Err(Error::Scope)
        ));
        let handle = db.f24_project(42, &project, d(1)).await?;
        assert_eq!(handle.scope(), project_scope(&owner, &workspace, &project));
        assert!(handle.settings().await?.is_none());
        drop(handle);
        let cas = db.f24_cas_scope(42, &project).await?;
        assert_eq!(cas.owner(), &owner);
        assert_eq!(cas.workspace(), &workspace);
        assert_eq!(cas.project(), &project);
        assert_eq!(cas.digest(), project_scope(&owner, &workspace, &project));
        assert!(matches!(db.f24_cas_scope(43, &project).await, Err(Error::Owner)));
        db.retire_project(42, &project).await?;
        assert_eq!(db.f24_cas_scope(42, &project).await?, cas);
        assert!(matches!(
            db.f24_project(42, &project, d(1)).await,
            Err(Error::Scope)
        ));
        db.close().await;
        Ok(())
    }
    #[tokio::test]
    async fn recovery_rejects_unbound_scope_before_quarantine()
    -> Result<(), Box<dyn std::error::Error>> {
        let (_dir, mut db, _, _, _) = fixture(true).await?;
        // A bad but structurally valid scope digest is not trusted.
        let owner = OwnerId::parse("f24-owner").map_err(|_| "owner")?;
        sqlx::query("INSERT INTO f24_scope_bindings(scope,owner_id,workspace_id,project_id) VALUES(?,?,?,?)")
            .bind(d(99).as_slice()).bind(owner.as_str()).bind("f24-workspace").bind("f24-project")
            .execute(&db.pool).await?;
        assert_eq!(db.recover_f24_metadata(42, d(1)).await, Err(Error::Corrupt));
        db.close().await;
        Ok(())
    }
    #[tokio::test]
    async fn recovery_includes_retired_projects_and_reads_existing_pool()
    -> Result<(), Box<dyn std::error::Error>> {
        let (_dir, mut db, owner, workspace, project) = fixture(true).await?;
        let scope = project_scope(&owner, &workspace, &project);
        let handle = db.f24_project(42, &project, d(1)).await?;
        assert_eq!(handle.scope(), scope);
        drop(handle);
        sqlx::query("INSERT INTO f24_journal_heads(scope,revision) VALUES(?,0)")
            .bind(scope.as_slice())
            .execute(&db.pool)
            .await?;
        db.retire_project(42, &project).await?;
        let report = db.recover_f24_metadata(42, d(1)).await?;
        assert_eq!(report.scopes, 1);
        assert!(report.metadata_clear());
        assert_eq!(db.inspect_f24_metadata(42, d(1)).await?, report);
        assert_eq!(db.inspect_f24_metadata(43, d(1)).await, Err(Error::Owner));
        db.close().await;
        Ok(())
    }

    #[tokio::test]
    async fn scope_fk_blocks_unbound_journals_and_foreign_workspace()
    -> Result<(), Box<dyn std::error::Error>> {
        let (_dir, mut db, owner, _, project) = fixture(true).await?;
        let wrong = WorkspaceId::parse("other-workspace").map_err(|_| "workspace")?;
        db.create_workspace(42, &wrong).await?;
        assert!(sqlx::query("INSERT INTO f24_scope_bindings(scope,owner_id,workspace_id,project_id) VALUES(?,?,?,?)")
            .bind(d(99).as_slice()).bind(owner.as_str()).bind(wrong.as_str()).bind(project.as_str())
            .execute(&db.pool).await.is_err());
        assert!(
            sqlx::query("INSERT INTO f24_journal_heads(scope,revision) VALUES(?,0)")
                .bind(d(99).as_slice())
                .execute(&db.pool)
                .await
                .is_err()
        );
        let h = db.f24_project(42, &project, d(1)).await?;
        let scope = h.scope();
        drop(h);
        assert!(
            sqlx::query("UPDATE f24_scope_bindings SET scope=? WHERE scope=?")
                .bind(d(99).as_slice())
                .bind(scope.as_slice())
                .execute(&db.pool)
                .await
                .is_err()
        );
        db.close().await;
        Ok(())
    }
    #[tokio::test]
    async fn trial_schema_fences_duplicate_and_terminal_replay()
    -> Result<(), Box<dyn std::error::Error>> {
        let (_dir, mut db, _, _, project) = fixture(true).await?;
        let h = db.f24_project(42, &project, d(1)).await?;
        let scope = h.scope();
        drop(h);
        let insert = "INSERT INTO f24_trial_steps(scope,campaign,sequence,state,payload,digest) VALUES(?,?,?,0,?,?)";
        sqlx::query(insert)
            .bind(scope.as_slice())
            .bind(d(7).as_slice())
            .bind(1i64)
            .bind(&b"x"[..])
            .bind(d(8).as_slice())
            .execute(&db.pool)
            .await?;
        assert!(
            sqlx::query(insert)
                .bind(scope.as_slice())
                .bind(d(7).as_slice())
                .bind(2i64)
                .bind(&b"x"[..])
                .bind(d(8).as_slice())
                .execute(&db.pool)
                .await
                .is_err()
        );
        assert!(
            sqlx::query("UPDATE f24_trial_steps SET state=2 WHERE scope=?")
                .bind(scope.as_slice())
                .execute(&db.pool)
                .await
                .is_err()
        );
        sqlx::query("UPDATE f24_trial_steps SET state=4 WHERE scope=?")
            .bind(scope.as_slice())
            .execute(&db.pool)
            .await?;
        db.retire_project(42, &project).await?;
        sqlx::query("UPDATE f24_trial_steps SET state=3 WHERE scope=?")
            .bind(scope.as_slice())
            .execute(&db.pool)
            .await?;
        assert!(
            sqlx::query(insert)
                .bind(scope.as_slice())
                .bind(d(7).as_slice())
                .bind(2i64)
                .bind(&b"x"[..])
                .bind(d(8).as_slice())
                .execute(&db.pool)
                .await
                .is_err()
        );
        db.close().await;
        Ok(())
    }
}
