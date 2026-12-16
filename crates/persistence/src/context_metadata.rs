//! Offline context ledger. A receipt is host-supplied metadata, not proof of
//! tokenization, provider state, export permission or successful compaction.
use crate::cas_metadata::{decode_hash, valid_hash, valid_id};
use crate::physical_cas::put_physical_ref_on;
use crate::scheduled_jobs::{int, owner, uint};
use crate::{
    CasNamespace, CasObject, CasPhysicalLimits, Instance, MAX_CAS_INLINE_BYTES, PreferenceScope,
    Result, ScheduleArtifact, StoreError, VerifiedBlob,
};
use ai_domain::SessionId;
use sha2::{Digest, Sha256};
use sqlx::{Sqlite, Transaction};
use std::collections::BTreeSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContextCategory {
    System,
    Policy,
    Objective,
    User,
    ProjectInstructions,
    Skill,
    ToolSchema,
    History,
    File,
    Attachment,
    ToolCall,
    ToolResult,
    Memory,
    Summary,
    Overhead,
    Decision,
    Pending,
    Evidence,
    Approval,
    Revision,
}
impl ContextCategory {
    pub(super) fn parse(s: &str) -> Result<Self> {
        match s {
            "system" => Ok(Self::System),
            "policy" => Ok(Self::Policy),
            "objective" => Ok(Self::Objective),
            "user" => Ok(Self::User),
            "project_instructions" => Ok(Self::ProjectInstructions),
            "skill" => Ok(Self::Skill),
            "tool_schema" => Ok(Self::ToolSchema),
            "history" => Ok(Self::History),
            "file" => Ok(Self::File),
            "attachment" => Ok(Self::Attachment),
            "tool_call" => Ok(Self::ToolCall),
            "tool_result" => Ok(Self::ToolResult),
            "memory" => Ok(Self::Memory),
            "summary" => Ok(Self::Summary),
            "overhead" => Ok(Self::Overhead),
            "decision" => Ok(Self::Decision),
            "pending" => Ok(Self::Pending),
            "evidence" => Ok(Self::Evidence),
            "approval" => Ok(Self::Approval),
            "revision" => Ok(Self::Revision),
            _ => Err(StoreError::Integrity),
        }
    }
    fn as_str(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Policy => "policy",
            Self::Objective => "objective",
            Self::User => "user",
            Self::ProjectInstructions => "project_instructions",
            Self::Skill => "skill",
            Self::ToolSchema => "tool_schema",
            Self::History => "history",
            Self::File => "file",
            Self::Attachment => "attachment",
            Self::ToolCall => "tool_call",
            Self::ToolResult => "tool_result",
            Self::Memory => "memory",
            Self::Summary => "summary",
            Self::Overhead => "overhead",
            Self::Decision => "decision",
            Self::Pending => "pending",
            Self::Evidence => "evidence",
            Self::Approval => "approval",
            Self::Revision => "revision",
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContextConfidentiality {
    LocalOnly,
    ExportAuthorized,
}
impl ContextConfidentiality {
    pub(super) fn parse(s: &str) -> Result<Self> {
        match s {
            "local_only" => Ok(Self::LocalOnly),
            "export_authorized" => Ok(Self::ExportAuthorized),
            _ => Err(StoreError::Integrity),
        }
    }
    fn as_str(self) -> &'static str {
        match self {
            Self::LocalOnly => "local_only",
            Self::ExportAuthorized => "export_authorized",
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContextItemDraft {
    pub id: String,
    pub origin_ref: String,
    pub category: ContextCategory,
    pub content: ScheduleArtifact,
    pub bytes: u64,
    pub confidentiality: ContextConfidentiality,
    pub critical: bool,
    pub summary_sources: Vec<String>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenObservation {
    Unknown,
    Estimated(u64),
    Measured(u64),
}
impl TokenObservation {
    pub(super) fn parts(self) -> Result<(&'static str, Option<i64>)> {
        match self {
            Self::Unknown => Ok(("unknown", None)),
            Self::Estimated(n) => Ok(("estimated", Some(int(n)?))),
            Self::Measured(n) => Ok(("measured", Some(int(n)?))),
        }
    }
    pub(super) fn parse(kind: &str, count: Option<i64>) -> Result<Self> {
        match (kind, count) {
            ("unknown", None) => Ok(Self::Unknown),
            ("estimated", Some(n)) => Ok(Self::Estimated(uint(n)?)),
            ("measured", Some(n)) => Ok(Self::Measured(uint(n)?)),
            _ => Err(StoreError::Integrity),
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContextMember {
    pub id: String,
    pub pinned: bool,
    pub tokens: TokenObservation,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContextRevisionDraft {
    pub snapshot_hash: [u8; 32],
    pub model_hash: [u8; 32],
    pub tokenizer_hash: [u8; 32],
    pub template_tools_hash: [u8; 32],
    pub window_tokens: u64,
    pub output_reserve: u64,
    pub margin: u64,
    pub members: Vec<ContextMember>,
    pub prompt_hash: [u8; 32],
    pub total_tokens: TokenObservation,
    pub evidence_ref: String,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContextChangeKind {
    Compact,
    Undo,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContextChange {
    pub kind: ContextChangeKind,
    pub idempotency_key: String,
    pub review_ref: String,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContextRevisionRecord {
    pub revision: u64,
    pub parent: Option<u64>,
    pub snapshot_hash: [u8; 32],
    pub created_ms: u64,
    pub sealed_ms: u64,
    pub available_tokens: u64,
    pub total_tokens: TokenObservation,
    pub members: Vec<ContextMember>,
    pub change: Option<ContextChangeKind>,
}
fn valid_artifact(a: &ScheduleArtifact) -> bool {
    valid_id(&a.id) && valid_hash(&a.hash)
}
fn flag(v: bool) -> i64 {
    if v { 1 } else { 0 }
}

fn validate_context_item(d: &ContextItemDraft) -> Result<()> {
    // Attachment items require the dedicated physical lineage writer.
    if d.category == ContextCategory::Attachment
        || !valid_id(&d.id)
        || !valid_id(&d.origin_ref)
        || !valid_artifact(&d.content)
        || d.bytes == 0
        || d.summary_sources.len() > 128
        || d.summary_sources.iter().any(|s| !valid_id(s) || s == &d.id)
        || d.summary_sources.iter().collect::<BTreeSet<_>>().len() != d.summary_sources.len()
        || (d.category == ContextCategory::Summary) != (!d.summary_sources.is_empty())
    {
        return Err(StoreError::ContextTransition);
    }
    Ok(())
}
async fn insert_context_item_on(
    tx: &mut Transaction<'_, Sqlite>,
    owner: &str,
    session: &SessionId,
    d: &ContextItemDraft,
    now: u64,
) -> Result<()> {
    sqlx::query("INSERT INTO context_item(owner_id,session_id,item_id,origin_ref,category,content_ref,content_hash,bytes,created_ms,confidentiality,critical) VALUES(?,?,?,?,?,?,?,?,?,?,?)")
            .bind(owner).bind(session.as_str()).bind(&d.id).bind(&d.origin_ref).bind(d.category.as_str()).bind(&d.content.id)
            .bind(d.content.hash.as_slice()).bind(int(d.bytes)?).bind(int(now)?).bind(d.confidentiality.as_str()).bind(flag(d.critical))
            .execute(&mut **tx).await?;
    for (i, s) in d.summary_sources.iter().enumerate() {
        sqlx::query("INSERT INTO context_summary_source(owner_id,session_id,summary_id,ordinal,source_id) VALUES(?,?,?,?,?)")
                .bind(owner).bind(session.as_str()).bind(&d.id).bind((i+1) as i64).bind(s).execute(&mut **tx).await?;
    }
    Ok(())
}

impl Instance {
    /// Record immutable item and summary lineage in one transaction. Source
    /// order is explicit. Summary is not created by this API; CAS must exist.
    pub async fn record_context_item(
        &mut self,
        uid: u32,
        session: &SessionId,
        d: &ContextItemDraft,
        now: u64,
    ) -> Result<()> {
        validate_context_item(d)?;
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Session(session.clone())).await?;
        insert_context_item_on(&mut tx, &owner, session, d, now).await?;
        tx.commit().await?;
        Ok(())
    }

    /// Physical writer for local text items (not attachments). Exact caller
    /// digest, bytes, UTF-8 and SQL lineage; no role or permission inference.
    /// CAS metadata and item commit together; a failed DB write can leave
    /// an audited orphan file. Never creates a summary from history itself.
    pub async fn import_context_text(
        &mut self,
        uid: u32,
        session: &SessionId,
        d: &ContextItemDraft,
        text: &str,
        now: u64,
        limits: CasPhysicalLimits,
    ) -> Result<()> {
        validate_context_item(d)?;
        let bytes = text.as_bytes();
        let hash: [u8; 32] = Sha256::digest(bytes).into();
        if d.bytes != bytes.len() as u64 || d.content.hash != hash {
            return Err(StoreError::ContextTransition);
        }
        if d.bytes > MAX_CAS_INLINE_BYTES {
            return Err(StoreError::CasLimit);
        }
        let scope = PreferenceScope::Session(session.clone());
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &scope).await?;
        let exists:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM context_item WHERE owner_id=? AND session_id=? AND item_id=?) OR EXISTS(SELECT 1 FROM cas_ref WHERE owner_id=? AND scope_kind=3 AND scope_id=? AND namespace='artifact' AND object_id=?)")
            .bind(&owner).bind(session.as_str()).bind(&d.id).bind(&owner).bind(session.as_str()).bind(&d.content.id).fetch_one(&mut *tx).await?;
        if exists != 0 {
            return Err(StoreError::ContextTransition);
        }
        let object = CasObject {
            namespace: CasNamespace::Artifact,
            id: d.content.id.clone(),
        };
        put_physical_ref_on(
            &self.directory,
            &mut tx,
            &owner,
            &scope,
            &object,
            VerifiedBlob {
                hash,
                bytes: d.bytes,
            },
            now,
            false,
            limits,
            bytes,
            |_| true,
            |_| Ok(()),
        )
        .await?;
        insert_context_item_on(&mut tx, &owner, session, d, now).await?;
        tx.commit()
            .await
            .map_err(|_| StoreError::CasMetadataCommitUnknown)?;
        Ok(())
    }

    /// Append ordered membership, receipt and optional reviewed change as one
    /// transaction. An invalid compact/undo rolls back the entire revision.
    /// No tokenization or actual provider compaction is performed.
    pub async fn append_context_revision(
        &mut self,
        uid: u32,
        session: &SessionId,
        expected: u64,
        d: &ContextRevisionDraft,
        change: Option<&ContextChange>,
        now: u64,
    ) -> Result<u64> {
        let available = d
            .window_tokens
            .checked_sub(d.output_reserve)
            .and_then(|n| n.checked_sub(d.margin))
            .filter(|n| *n > 0);
        if available.is_none()
            || [
                &d.snapshot_hash,
                &d.model_hash,
                &d.tokenizer_hash,
                &d.template_tools_hash,
                &d.prompt_hash,
            ]
            .iter()
            .any(|h| !valid_hash(h))
            || !valid_id(&d.evidence_ref)
            || d.members.len() > 512
            || d.members.iter().any(|m| !valid_id(&m.id))
            || d.members
                .iter()
                .map(|m| &m.id)
                .collect::<BTreeSet<_>>()
                .len()
                != d.members.len()
            || change.is_some_and(|c| {
                expected == 0 || !valid_id(&c.idempotency_key) || !valid_id(&c.review_ref)
            })
        {
            return Err(StoreError::ContextTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Session(session.clone())).await?;
        let current:i64=sqlx::query_scalar("SELECT coalesce(max(revision_no),0) FROM context_revision WHERE owner_id=? AND session_id=?")
            .bind(&owner).bind(session.as_str()).fetch_one(&mut *tx).await?;
        if current != int(expected)? {
            return Err(StoreError::ContextTransition);
        }
        if change.is_some_and(|c| c.kind == ContextChangeKind::Compact) {
            crate::context_compaction::check_compaction_shape(
                &mut tx, &owner, session, current, &d.members,
            )
            .await?;
        }
        let next = current.checked_add(1).ok_or(StoreError::IntegerRange)?;
        let parent = if current == 0 { None } else { Some(current) };
        let now = int(now)?;
        sqlx::query("INSERT INTO context_revision(owner_id,session_id,revision_no,parent_no,snapshot_hash,model_hash,tokenizer_hash,template_tools_hash,window_tokens,output_reserve,margin,created_ms) VALUES(?,?,?,?,?,?,?,?,?,?,?,?)")
            .bind(&owner).bind(session.as_str()).bind(next).bind(parent).bind(d.snapshot_hash.as_slice()).bind(d.model_hash.as_slice())
            .bind(d.tokenizer_hash.as_slice()).bind(d.template_tools_hash.as_slice()).bind(int(d.window_tokens)?).bind(int(d.output_reserve)?).bind(int(d.margin)?).bind(now)
            .execute(&mut *tx).await?;
        for (i, m) in d.members.iter().enumerate() {
            let (kind, count) = m.tokens.parts()?;
            sqlx::query("INSERT INTO context_revision_item(owner_id,session_id,revision_no,ordinal,item_id,pinned,token_count,token_kind) VALUES(?,?,?,?,?,?,?,?)")
                .bind(&owner).bind(session.as_str()).bind(next).bind((i+1) as i64).bind(&m.id).bind(flag(m.pinned)).bind(count).bind(kind)
                .execute(&mut *tx).await?;
        }
        let (observation, total) = d.total_tokens.parts()?;
        sqlx::query("INSERT INTO context_receipt(owner_id,session_id,revision_no,prompt_hash,total_tokens,observation,evidence_ref,sealed_ms) VALUES(?,?,?,?,?,?,?,?)")
            .bind(&owner).bind(session.as_str()).bind(next).bind(d.prompt_hash.as_slice()).bind(total).bind(observation).bind(&d.evidence_ref).bind(now)
            .execute(&mut *tx).await?;
        if let Some(c) = change {
            // Require identical budget as well as schema/tokenizer/model identity
            // for a meaningful before/after comparison. No inferred savings.
            let same:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM context_revision WHERE owner_id=? AND session_id=? AND revision_no=? AND window_tokens=? AND output_reserve=? AND margin=?)")
                .bind(&owner).bind(session.as_str()).bind(current).bind(int(d.window_tokens)?).bind(int(d.output_reserve)?).bind(int(d.margin)?)
                .fetch_one(&mut *tx).await?;
            if same != 1 {
                return Err(StoreError::ContextTransition);
            }
            sqlx::query("INSERT INTO context_compaction(owner_id,session_id,after_no,before_no,idempotency_key,kind,review_ref,recorded_ms) VALUES(?,?,?,?,?,?,?,?)")
                .bind(&owner).bind(session.as_str()).bind(next).bind(current).bind(&c.idempotency_key)
                .bind(match c.kind {ContextChangeKind::Compact=>"compact",ContextChangeKind::Undo=>"undo"}).bind(&c.review_ref).bind(now)
                .execute(&mut *tx).await?;
        }
        tx.commit().await?;
        uint(next)
    }

    /// Exact sealed revision or latest. An unsealed latest fails closed;
    /// never silently fall back. The snapshot contains no plaintext.
    pub async fn read_context_revision(
        &self,
        uid: u32,
        session: &SessionId,
        revision: Option<u64>,
    ) -> Result<Option<ContextRevisionRecord>> {
        if revision == Some(0) {
            return Err(StoreError::ContextTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Session(session.clone())).await?;
        let row:Option<(i64,Option<i64>,Vec<u8>,i64,i64,i64,i64,Option<i64>,Option<String>,Option<i64>,Option<String>)>=sqlx::query_as(
            "SELECT r.revision_no,r.parent_no,r.snapshot_hash,r.created_ms,r.window_tokens,r.output_reserve,r.margin,c.total_tokens,c.observation,c.sealed_ms,x.kind FROM context_revision r LEFT JOIN context_receipt c USING(owner_id,session_id,revision_no) LEFT JOIN context_compaction x ON x.owner_id=r.owner_id AND x.session_id=r.session_id AND x.after_no=r.revision_no WHERE r.owner_id=?1 AND r.session_id=?2 AND (?3 IS NULL OR r.revision_no=?3) ORDER BY r.revision_no DESC LIMIT 1")
            .bind(&owner).bind(session.as_str()).bind(revision.map(int).transpose()?).fetch_optional(&mut *tx).await?;
        let Some((
            rev,
            parent,
            hash,
            created,
            window,
            reserve,
            margin,
            total,
            observation,
            sealed,
            change,
        )) = row
        else {
            tx.commit().await?;
            return Ok(None);
        };
        let sealed = sealed.ok_or(StoreError::ContextTransition)?;
        let observation = observation.ok_or(StoreError::Integrity)?;
        let margin = uint(margin)?;
        let available = uint(window)?
            .checked_sub(uint(reserve)?)
            .and_then(|n| n.checked_sub(margin))
            .filter(|n| *n > 0)
            .ok_or(StoreError::Integrity)?;
        if rev <= 0 || sealed < created || parent != (if rev == 1 { None } else { Some(rev - 1) }) {
            return Err(StoreError::Integrity);
        }
        let rows:Vec<(i64,String,i64,Option<i64>,String)>=sqlx::query_as("SELECT ordinal,item_id,pinned,token_count,token_kind FROM context_revision_item WHERE owner_id=? AND session_id=? AND revision_no=? ORDER BY ordinal LIMIT 513")
            .bind(&owner).bind(session.as_str()).bind(rev).fetch_all(&mut *tx).await?;
        if rows.len() > 512 {
            return Err(StoreError::Integrity);
        }
        let mut members = Vec::new();
        for (ordinal, id, pin, count, kind) in rows {
            if ordinal != members.len() as i64 + 1 || !valid_id(&id) || !matches!(pin, 0 | 1) {
                return Err(StoreError::Integrity);
            }
            members.push(ContextMember {
                id,
                pinned: pin == 1,
                tokens: TokenObservation::parse(&kind, count)?,
            });
        }
        let change = match change.as_deref() {
            None => None,
            Some("compact") => Some(ContextChangeKind::Compact),
            Some("undo") => Some(ContextChangeKind::Undo),
            _ => return Err(StoreError::Integrity),
        };
        tx.commit().await?;
        Ok(Some(ContextRevisionRecord {
            revision: uint(rev)?,
            parent: parent.map(uint).transpose()?,
            snapshot_hash: decode_hash(hash)?,
            created_ms: uint(created)?,
            sealed_ms: uint(sealed)?,
            available_tokens: available,
            total_tokens: TokenObservation::parse(&observation, total)?,
            members,
            change,
        }))
    }
}
