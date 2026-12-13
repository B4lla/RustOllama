//! Durable test profile/job authoring and recovery metadata. No command
//! execution, attempt admission, result writer or fabricated success.
use crate::cas_metadata::{decode_hash, valid_hash, valid_id};
use crate::scheduled_jobs::{int, owner, uint};
use crate::{Instance, PreferenceScope, Result, ScheduleArtifact, StoreError};
use ai_domain::{ProjectId, WorkspaceId};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TestOs {
    Windows,
    Linux,
    Macos,
}
impl TestOs {
    fn name(self) -> &'static str {
        match self {
            Self::Windows => "windows",
            Self::Linux => "linux",
            Self::Macos => "macos",
        }
    }
    fn parse(s: &str) -> Result<Self> {
        match s {
            "windows" => Ok(Self::Windows),
            "linux" => Ok(Self::Linux),
            "macos" => Ok(Self::Macos),
            _ => Err(StoreError::Integrity),
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TestArch {
    X86_64,
    Aarch64,
}
impl TestArch {
    fn name(self) -> &'static str {
        match self {
            Self::X86_64 => "x86_64",
            Self::Aarch64 => "aarch64",
        }
    }
    fn parse(s: &str) -> Result<Self> {
        match s {
            "x86_64" => Ok(Self::X86_64),
            "aarch64" => Ok(Self::Aarch64),
            _ => Err(StoreError::Integrity),
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TestProfileDraft {
    pub id: String,
    pub profile: ScheduleArtifact,
    pub policy_hash: [u8; 32],
    pub review_ref: String,
    pub os: TestOs,
    pub arch: TestArch,
    pub timeout_ms: u64,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TestProfileRecord {
    pub id: String,
    pub revision: u64,
    pub profile: ScheduleArtifact,
    pub policy_hash: [u8; 32],
    pub os: TestOs,
    pub arch: TestArch,
    pub timeout_ms: u64,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TestJobDraft {
    pub id: String,
    pub profile_id: String,
    pub profile_revision: u64,
    pub workspace: WorkspaceId,
    pub revision_id: String,
    pub idempotency_key: String,
    pub deadline_ms: u64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TestJobState {
    Queued,
    Reserved,
    Running,
    CancelRequested,
    Unknown,
    Completed,
    Failed,
    Cancelled,
}
impl TestJobState {
    fn parse(s: &str) -> Result<Self> {
        match s {
            "queued" => Ok(Self::Queued),
            "reserved" => Ok(Self::Reserved),
            "running" => Ok(Self::Running),
            "cancel_requested" => Ok(Self::CancelRequested),
            "unknown" => Ok(Self::Unknown),
            "completed" => Ok(Self::Completed),
            "failed" => Ok(Self::Failed),
            "cancelled" => Ok(Self::Cancelled),
            _ => Err(StoreError::Integrity),
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TestJobRecord {
    pub id: String,
    pub profile_id: String,
    pub profile_revision: u64,
    pub revision_id: String,
    pub state: TestJobState,
    pub created_ms: u64,
    pub deadline_ms: u64,
    pub has_attempt: bool,
    pub has_result: bool,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TestJobPage {
    pub records: Vec<TestJobRecord>,
    pub next: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TestResultRecord {
    pub result: ScheduleArtifact,
    pub exit_code: Option<i32>,
    pub duration_ms: Option<u64>,
    pub recorded_ms: u64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TestRecovery {
    pub unknown: u64,
    pub expired: u64,
    pub more: bool,
}
impl Instance {
    pub async fn append_test_profile(
        &mut self,
        uid: u32,
        p: &ProjectId,
        expected: u64,
        d: &TestProfileDraft,
        now: u64,
    ) -> Result<u64> {
        if !valid_id(&d.id)
            || !valid_id(&d.profile.id)
            || !valid_hash(&d.profile.hash)
            || !valid_hash(&d.policy_hash)
            || !valid_id(&d.review_ref)
            || d.timeout_ms == 0
        {
            return Err(StoreError::TestTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Project(p.clone())).await?;
        let current:i64=sqlx::query_scalar("SELECT coalesce(max(revision_no),0) FROM test_profile_revision WHERE owner_id=? AND project_id=? AND profile_id=?").bind(&owner).bind(p.as_str()).bind(&d.id).fetch_one(&mut *tx).await?;
        if current != int(expected)? {
            return Err(StoreError::TestTransition);
        }
        let rev = current.checked_add(1).ok_or(StoreError::IntegerRange)?;
        sqlx::query("INSERT INTO test_profile_revision(owner_id,project_id,profile_id,revision_no,profile_ref,profile_hash,policy_hash,review_ref,os,arch,timeout_ms,recorded_ms) VALUES(?,?,?,?,?,?,?,?,?,?,?,?)")
            .bind(&owner).bind(p.as_str()).bind(&d.id).bind(rev).bind(&d.profile.id).bind(d.profile.hash.as_slice()).bind(d.policy_hash.as_slice()).bind(&d.review_ref).bind(d.os.name()).bind(d.arch.name()).bind(int(d.timeout_ms)?).bind(int(now)?).execute(&mut *tx).await?;
        tx.commit().await?;
        uint(rev)
    }
    pub async fn current_test_profile(
        &self,
        uid: u32,
        p: &ProjectId,
        id: &str,
    ) -> Result<Option<TestProfileRecord>> {
        if !valid_id(id) {
            return Err(StoreError::TestTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Project(p.clone())).await?;
        let row:Option<(i64,String,Vec<u8>,Vec<u8>,String,String,i64)>=sqlx::query_as("SELECT revision_no,profile_ref,profile_hash,policy_hash,os,arch,timeout_ms FROM test_profile_revision WHERE owner_id=? AND project_id=? AND profile_id=? ORDER BY revision_no DESC LIMIT 1").bind(&owner).bind(p.as_str()).bind(id).fetch_optional(&mut *tx).await?;
        let result = row
            .map(|(rev, r, h, policy, os, arch, t)| {
                if rev <= 0 || !valid_id(&r) || t <= 0 {
                    return Err(StoreError::Integrity);
                }
                Ok(TestProfileRecord {
                    id: id.into(),
                    revision: uint(rev)?,
                    profile: ScheduleArtifact {
                        id: r,
                        hash: decode_hash(h)?,
                    },
                    policy_hash: decode_hash(policy)?,
                    os: TestOs::parse(&os)?,
                    arch: TestArch::parse(&arch)?,
                    timeout_ms: uint(t)?,
                })
            })
            .transpose()?;
        tx.commit().await?;
        Ok(result)
    }
    /// Author a queued declaration only. Exact immutable duplicate is a no-op;
    /// conflicting job ID/key is rejected. No automatic retries or dispatch.
    pub async fn record_test_job(
        &mut self,
        uid: u32,
        p: &ProjectId,
        d: &TestJobDraft,
        now: u64,
    ) -> Result<bool> {
        if !valid_id(&d.id)
            || !valid_id(&d.profile_id)
            || !valid_id(&d.revision_id)
            || !valid_id(&d.idempotency_key)
            || d.profile_revision == 0
            || d.deadline_ms <= now
        {
            return Err(StoreError::TestTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Project(p.clone())).await?;
        let exact:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM test_job WHERE owner_id=? AND job_id=? AND project_id=? AND profile_id=? AND profile_revision=? AND workspace_id=? AND revision_id=? AND idempotency_key=? AND created_ms=? AND deadline_ms=?)")
            .bind(&owner).bind(&d.id).bind(p.as_str()).bind(&d.profile_id).bind(int(d.profile_revision)?).bind(d.workspace.as_str()).bind(&d.revision_id).bind(&d.idempotency_key).bind(int(now)?).bind(int(d.deadline_ms)?).fetch_one(&mut *tx).await?;
        if exact == 1 {
            tx.commit().await?;
            return Ok(false);
        }
        let head:Option<String>=sqlx::query_scalar("SELECT revision_id FROM workspace_revision WHERE owner_id=? AND workspace_id=? ORDER BY epoch DESC,seq DESC LIMIT 1").bind(&owner).bind(d.workspace.as_str()).fetch_optional(&mut *tx).await?;
        if head.as_deref() != Some(d.revision_id.as_str()) {
            return Err(StoreError::TestTransition);
        }
        sqlx::query("INSERT INTO test_job VALUES(?,?,?,?,?,?,?,?,?,?)")
            .bind(&owner)
            .bind(&d.id)
            .bind(p.as_str())
            .bind(&d.profile_id)
            .bind(int(d.profile_revision)?)
            .bind(d.workspace.as_str())
            .bind(&d.revision_id)
            .bind(&d.idempotency_key)
            .bind(int(now)?)
            .bind(int(d.deadline_ms)?)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(true)
    }
    /// Cancel only queued, unattempted metadata, not a running test.
    pub async fn cancel_test_draft(
        &mut self,
        uid: u32,
        p: &ProjectId,
        id: &str,
        now: u64,
    ) -> Result<()> {
        if !valid_id(id) {
            return Err(StoreError::TestTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Project(p.clone())).await?;
        let n=sqlx::query("INSERT INTO test_job_event(owner_id,job_id,seq,state,recorded_ms) SELECT j.owner_id,j.job_id,1,'cancelled',?1 FROM test_job j JOIN test_job_status s USING(owner_id,job_id) WHERE j.owner_id=?2 AND j.project_id=?3 AND j.job_id=?4 AND s.state='queued' AND NOT EXISTS(SELECT 1 FROM test_job_attempt a WHERE a.owner_id=j.owner_id AND a.job_id=j.job_id)").bind(int(now)?).bind(&owner).bind(p.as_str()).bind(id).execute(&mut *tx).await?.rows_affected();
        if n != 1 {
            return Err(StoreError::TestTransition);
        }
        tx.commit().await?;
        Ok(())
    }
    /// Offline recovery under exclusive lease before admission. Unknown
    /// retains BOTH resource and snapshot leases; expiry closes only drafts.
    pub async fn recover_test_jobs(
        &mut self,
        uid: u32,
        p: &ProjectId,
        now: u64,
        limit: u32,
    ) -> Result<TestRecovery> {
        if !(1..=128).contains(&limit) {
            return Err(StoreError::TestTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Project(p.clone())).await?;
        let at = int(now)?;
        let reverse:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM test_job_event e JOIN test_job j USING(owner_id,job_id) JOIN test_job_status s USING(owner_id,job_id) WHERE j.owner_id=? AND j.project_id=? AND s.state IN ('reserved','running','cancel_requested') AND e.recorded_ms>?)").bind(&owner).bind(p.as_str()).bind(at).fetch_one(&mut *tx).await?;
        if reverse != 0 {
            return Err(StoreError::TestTransition);
        }
        let unknown=sqlx::query("INSERT INTO test_job_event(owner_id,job_id,seq,state,recorded_ms) SELECT j.owner_id,j.job_id,(SELECT max(e.seq)+1 FROM test_job_event e WHERE e.owner_id=j.owner_id AND e.job_id=j.job_id),'unknown',?1 FROM test_job j JOIN test_job_status s USING(owner_id,job_id) WHERE j.owner_id=?2 AND j.project_id=?3 AND s.state IN ('reserved','running','cancel_requested') ORDER BY j.job_id LIMIT ?4").bind(at).bind(&owner).bind(p.as_str()).bind(i64::from(limit)).execute(&mut *tx).await?.rows_affected();
        let remaining = u64::from(limit)
            .checked_sub(unknown)
            .ok_or(StoreError::Integrity)?;
        let expired=sqlx::query("INSERT INTO test_job_event(owner_id,job_id,seq,state,recorded_ms) SELECT j.owner_id,j.job_id,1,'cancelled',?1 FROM test_job j JOIN test_job_status s USING(owner_id,job_id) WHERE j.owner_id=?2 AND j.project_id=?3 AND s.state='queued' AND j.deadline_ms<=?1 AND NOT EXISTS(SELECT 1 FROM test_job_attempt a WHERE a.owner_id=j.owner_id AND a.job_id=j.job_id) ORDER BY j.job_id LIMIT ?4").bind(at).bind(&owner).bind(p.as_str()).bind(int(remaining)?).execute(&mut *tx).await?.rows_affected();
        let more:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM test_job j JOIN test_job_status s USING(owner_id,job_id) WHERE j.owner_id=?1 AND j.project_id=?2 AND (s.state IN ('reserved','running','cancel_requested') OR (s.state='queued' AND j.deadline_ms<=?3)))").bind(&owner).bind(p.as_str()).bind(at).fetch_one(&mut *tx).await?;
        tx.commit().await?;
        Ok(TestRecovery {
            unknown,
            expired,
            more: more != 0,
        })
    }
    pub async fn list_test_jobs(
        &self,
        uid: u32,
        p: &ProjectId,
        after: Option<&str>,
        limit: u32,
    ) -> Result<TestJobPage> {
        if !(1..=64).contains(&limit) || after.is_some_and(|s| !valid_id(s)) {
            return Err(StoreError::TestTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Project(p.clone())).await?;
        let rows:Vec<(String,String,i64,String,String,i64,i64,i64,i64)>=sqlx::query_as("SELECT j.job_id,j.profile_id,j.profile_revision,j.revision_id,s.state,j.created_ms,j.deadline_ms,EXISTS(SELECT 1 FROM test_job_attempt a WHERE a.owner_id=j.owner_id AND a.job_id=j.job_id),EXISTS(SELECT 1 FROM test_job_result r WHERE r.owner_id=j.owner_id AND r.job_id=j.job_id) FROM test_job j JOIN test_job_status s USING(owner_id,job_id) WHERE j.owner_id=? AND j.project_id=? AND j.job_id>? ORDER BY j.job_id LIMIT ?").bind(&owner).bind(p.as_str()).bind(after.unwrap_or("")).bind(i64::from(limit)+1).fetch_all(&mut *tx).await?;
        let mut records = Vec::new();
        for (id, profile, rev, workspace_rev, state, a, x, attempt, result) in rows {
            if !valid_id(&id)
                || !valid_id(&profile)
                || !valid_id(&workspace_rev)
                || rev <= 0
                || x <= a
                || !matches!(attempt, 0 | 1)
                || !matches!(result, 0 | 1)
                || result > attempt
            {
                return Err(StoreError::Integrity);
            }
            records.push(TestJobRecord {
                id,
                profile_id: profile,
                profile_revision: uint(rev)?,
                revision_id: workspace_rev,
                state: TestJobState::parse(&state)?,
                created_ms: uint(a)?,
                deadline_ms: uint(x)?,
                has_attempt: attempt == 1,
                has_result: result == 1,
            });
        }
        let next = if records.len() > limit as usize {
            let _ = records.pop();
            Some(records.last().ok_or(StoreError::Integrity)?.id.clone())
        } else {
            None
        };
        tx.commit().await?;
        Ok(TestJobPage { records, next })
    }
    /// Read declared result, not a verified execution. Missing duration/exit
    /// code remains unknown; result presence does not imply completion.
    pub async fn read_test_result(
        &self,
        uid: u32,
        p: &ProjectId,
        id: &str,
    ) -> Result<Option<TestResultRecord>> {
        if !valid_id(id) {
            return Err(StoreError::TestTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Project(p.clone())).await?;
        let row:Option<(String,Vec<u8>,Option<i64>,Option<i64>,i64)>=sqlx::query_as("SELECT r.result_ref,r.result_hash,r.exit_code,r.duration_ms,r.recorded_ms FROM test_job_result r JOIN test_job j USING(owner_id,job_id,project_id) WHERE r.owner_id=? AND r.project_id=? AND r.job_id=?").bind(&owner).bind(p.as_str()).bind(id).fetch_optional(&mut *tx).await?;
        let result = row
            .map(|(r, h, e, d, at)| {
                if !valid_id(&r) {
                    return Err(StoreError::Integrity);
                }
                Ok(TestResultRecord {
                    result: ScheduleArtifact {
                        id: r,
                        hash: decode_hash(h)?,
                    },
                    exit_code: e
                        .map(|n| i32::try_from(n).map_err(|_| StoreError::Integrity))
                        .transpose()?,
                    duration_ms: d.map(uint).transpose()?,
                    recorded_ms: uint(at)?,
                })
            })
            .transpose()?;
        tx.commit().await?;
        Ok(result)
    }
}
