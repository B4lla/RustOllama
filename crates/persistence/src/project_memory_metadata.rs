//! Explicit project memory metadata. Actor references are not authenticated
//! consent. No semantic search, payload ingestion, export or physical purge.
use crate::cas_metadata::{decode_hash, valid_hash, valid_id};
use crate::scheduled_jobs::{int, owner, uint};
use crate::{Instance, PreferenceScope, Result, ScheduleArtifact, StoreError};
use ai_domain::ProjectId;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemoryKind {
    Decision,
    Reference,
    Episodic,
    Semantic,
}
impl MemoryKind {
    fn name(self) -> &'static str {
        match self {
            Self::Decision => "decision",
            Self::Reference => "reference",
            Self::Episodic => "episodic",
            Self::Semantic => "semantic",
        }
    }
    fn parse(s: &str) -> Result<Self> {
        match s {
            "decision" => Ok(Self::Decision),
            "reference" => Ok(Self::Reference),
            "episodic" => Ok(Self::Episodic),
            "semantic" => Ok(Self::Semantic),
            _ => Err(StoreError::Integrity),
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoryConsent {
    pub revision: u64,
    pub enabled: bool,
    pub recorded_ms: u64,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectMemoryDraft {
    pub id: String,
    pub kind: MemoryKind,
    pub content: ScheduleArtifact,
    pub evidence_ref: String,
    pub pinned: bool,
    pub expires_ms: Option<u64>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectMemoryRecord {
    pub id: String,
    pub revision: u64,
    pub consent: u64,
    pub kind: MemoryKind,
    pub content: ScheduleArtifact,
    pub pinned: bool,
    pub recorded_ms: u64,
    pub expires_ms: Option<u64>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectMemoryPage {
    pub records: Vec<ProjectMemoryRecord>,
    pub next: Option<String>,
}
fn next(current: i64, expected: u64) -> Result<i64> {
    if current != int(expected)? {
        return Err(StoreError::MemoryTransition);
    }
    current.checked_add(1).ok_or(StoreError::IntegerRange)
}
impl Instance {
    /// Exact consent revision, explicit actor label; disabled is not deletion.
    pub async fn set_project_memory_consent(
        &mut self,
        uid: u32,
        project: &ProjectId,
        expected: u64,
        enabled: bool,
        actor: &str,
        now: u64,
    ) -> Result<u64> {
        if !valid_id(actor) {
            return Err(StoreError::MemoryTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Project(project.clone())).await?;
        let current:i64=sqlx::query_scalar("SELECT coalesce(max(revision_no),0) FROM memory_consent_revision WHERE owner_id=? AND project_id=?")
            .bind(&owner).bind(project.as_str()).fetch_one(&mut *tx).await?;
        let rev = next(current, expected)?;
        sqlx::query("INSERT INTO memory_consent_revision VALUES(?,?,?,?,?,?)")
            .bind(&owner)
            .bind(project.as_str())
            .bind(rev)
            .bind(if enabled { 1_i64 } else { 0_i64 })
            .bind(actor)
            .bind(int(now)?)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        uint(rev)
    }
    pub async fn current_project_memory_consent(
        &self,
        uid: u32,
        project: &ProjectId,
    ) -> Result<Option<MemoryConsent>> {
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Project(project.clone())).await?;
        let row:Option<(i64,i64,i64)>=sqlx::query_as("SELECT revision_no,enabled,recorded_ms FROM memory_consent_revision WHERE owner_id=? AND project_id=? ORDER BY revision_no DESC LIMIT 1").bind(&owner).bind(project.as_str()).fetch_optional(&mut *tx).await?;
        let result = row
            .map(|(r, e, t)| {
                if !matches!(e, 0 | 1) {
                    return Err(StoreError::Integrity);
                }
                Ok(MemoryConsent {
                    revision: uint(r)?,
                    enabled: e == 1,
                    recorded_ms: uint(t)?,
                })
            })
            .transpose()?;
        tx.commit().await?;
        Ok(result)
    }
    /// Append against exact memory revision and current enabled consent.
    /// Prior consent epochs cannot be resurrected by reenabling memory.
    pub async fn append_project_memory(
        &mut self,
        uid: u32,
        project: &ProjectId,
        consent: u64,
        expected: u64,
        d: &ProjectMemoryDraft,
        now: u64,
    ) -> Result<u64> {
        if consent == 0
            || !valid_id(&d.id)
            || !valid_id(&d.content.id)
            || !valid_hash(&d.content.hash)
            || !valid_id(&d.evidence_ref)
            || d.expires_ms.is_some_and(|x| x <= now)
            || (d.kind == MemoryKind::Decision && d.expires_ms.is_some())
        {
            return Err(StoreError::MemoryTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Project(project.clone())).await?;
        let current:i64=sqlx::query_scalar("SELECT coalesce(max(revision_no),0) FROM project_memory_revision WHERE owner_id=? AND project_id=? AND memory_id=?").bind(&owner).bind(project.as_str()).bind(&d.id).fetch_one(&mut *tx).await?;
        let rev = next(current, expected)?;
        sqlx::query("INSERT INTO project_memory_revision(owner_id,project_id,memory_id,revision_no,consent_no,kind,content_ref,content_hash,evidence_ref,pinned,recorded_ms,expires_ms,deleted) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,0)")
            .bind(&owner).bind(project.as_str()).bind(&d.id).bind(rev).bind(int(consent)?).bind(d.kind.name()).bind(&d.content.id).bind(d.content.hash.as_slice())
            .bind(&d.evidence_ref).bind(if d.pinned {1_i64}else{0_i64}).bind(int(now)?).bind(d.expires_ms.map(int).transpose()?).execute(&mut *tx).await?;
        tx.commit().await?;
        uint(rev)
    }
    /// Explicit logical deletion, including pinned memories and old consent
    /// epochs, under current consent revision (enabled or disabled). No unlink.
    pub async fn tombstone_project_memory(
        &mut self,
        uid: u32,
        project: &ProjectId,
        id: &str,
        consent: u64,
        expected: u64,
        evidence: &str,
        now: u64,
    ) -> Result<u64> {
        if !valid_id(id) || !valid_id(evidence) || consent == 0 || expected == 0 {
            return Err(StoreError::MemoryTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Project(project.clone())).await?;
        let rev = int(expected)?
            .checked_add(1)
            .ok_or(StoreError::IntegerRange)?;
        let n=sqlx::query("INSERT INTO project_memory_revision(owner_id,project_id,memory_id,revision_no,consent_no,kind,evidence_ref,pinned,recorded_ms,deleted) SELECT owner_id,project_id,memory_id,?1,?2,kind,?3,0,?4,1 FROM project_memory_revision WHERE owner_id=?5 AND project_id=?6 AND memory_id=?7 AND revision_no=?8 AND deleted=0 AND revision_no=(SELECT max(p.revision_no) FROM project_memory_revision p WHERE p.owner_id=?5 AND p.project_id=?6 AND p.memory_id=?7)")
            .bind(rev).bind(int(consent)?).bind(evidence).bind(int(now)?).bind(&owner).bind(project.as_str()).bind(id).bind(int(expected)?).execute(&mut *tx).await?.rows_affected();
        if n != 1 {
            return Err(StoreError::MemoryTransition);
        }
        tx.commit().await?;
        uint(rev)
    }
    /// Only latest nondeleted memory in exact current enabled consent epoch,
    /// not expired at supplied UTC. No old-epoch fallback. No payload reads.
    pub async fn list_project_memory(
        &self,
        uid: u32,
        project: &ProjectId,
        consent: u64,
        now: u64,
        after: Option<&str>,
        limit: u32,
    ) -> Result<ProjectMemoryPage> {
        if consent == 0 || !(1..=64).contains(&limit) || after.is_some_and(|id| !valid_id(id)) {
            return Err(StoreError::MemoryTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Project(project.clone())).await?;
        let rows:Vec<(String,i64,String,String,Vec<u8>,i64,i64,Option<i64>)>=sqlx::query_as("SELECT m.memory_id,m.revision_no,m.kind,m.content_ref,m.content_hash,m.pinned,m.recorded_ms,m.expires_ms FROM project_memory_consent_current m JOIN memory_consent_revision c ON c.owner_id=m.owner_id AND c.project_id=m.project_id AND c.revision_no=m.consent_no WHERE m.owner_id=?1 AND m.project_id=?2 AND m.consent_no=?3 AND c.recorded_ms<=?4 AND m.recorded_ms<=?4 AND (m.expires_ms IS NULL OR m.expires_ms>?4) AND m.memory_id>?5 ORDER BY m.memory_id LIMIT ?6")
            .bind(&owner).bind(project.as_str()).bind(int(consent)?).bind(int(now)?).bind(after.unwrap_or("")).bind(i64::from(limit)+1).fetch_all(&mut *tx).await?;
        let mut records = Vec::new();
        for (id, rev, kind, content, hash, pin, at, expires) in rows {
            if !valid_id(&id)
                || !valid_id(&content)
                || rev <= 0
                || !matches!(pin, 0 | 1)
                || expires.is_some_and(|e| e <= at)
            {
                return Err(StoreError::Integrity);
            }
            records.push(ProjectMemoryRecord {
                id,
                revision: uint(rev)?,
                consent,
                kind: MemoryKind::parse(&kind)?,
                content: ScheduleArtifact {
                    id: content,
                    hash: decode_hash(hash)?,
                },
                pinned: pin == 1,
                recorded_ms: uint(at)?,
                expires_ms: expires.map(uint).transpose()?,
            });
        }
        let next = if records.len() > limit as usize {
            let _ = records.pop();
            Some(records.last().ok_or(StoreError::Integrity)?.id.clone())
        } else {
            None
        };
        tx.commit().await?;
        Ok(ProjectMemoryPage { records, next })
    }
}
