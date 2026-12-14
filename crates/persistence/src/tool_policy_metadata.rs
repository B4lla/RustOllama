//! Immutable, sealed policy declarations. No effective evaluation or grants.
use crate::cas_metadata::{decode_hash, valid_hash, valid_id};
use crate::scheduled_jobs::{int, owner, uint};
use crate::{Instance, PreferenceScope, Result, StoreError};
use std::collections::BTreeSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolAction {
    Read,
    Write,
    Execute,
    Network,
    Credential,
    Delete,
    GitMutation,
    Install,
}
impl ToolAction {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Write => "write",
            Self::Execute => "execute",
            Self::Network => "network",
            Self::Credential => "credential",
            Self::Delete => "delete",
            Self::GitMutation => "git_mutation",
            Self::Install => "install",
        }
    }
    pub(super) fn parse(s: &str) -> Result<Self> {
        match s {
            "read" => Ok(Self::Read),
            "write" => Ok(Self::Write),
            "execute" => Ok(Self::Execute),
            "network" => Ok(Self::Network),
            "credential" => Ok(Self::Credential),
            "delete" => Ok(Self::Delete),
            "git_mutation" => Ok(Self::GitMutation),
            "install" => Ok(Self::Install),
            _ => Err(StoreError::Integrity),
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PolicyDecision {
    Deny,
    Ask,
    Allow,
}
impl PolicyDecision {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::Deny => "deny",
            Self::Ask => "ask",
            Self::Allow => "allow",
        }
    }
    pub(super) fn parse(s: &str) -> Result<Self> {
        match s {
            "deny" => Ok(Self::Deny),
            "ask" => Ok(Self::Ask),
            "allow" => Ok(Self::Allow),
            _ => Err(StoreError::Integrity),
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolPolicyRule {
    pub id: String,
    pub action: ToolAction,
    pub decision: PolicyDecision,
    pub target_hash: Option<[u8; 32]>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolPolicySnapshot {
    pub revision: u64,
    pub policy_hash: [u8; 32],
    pub created_ms: u64,
    pub sealed_ms: u64,
    pub rules: Vec<ToolPolicyRule>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolPolicyRevisionSummary {
    pub revision: u64,
    pub policy_hash: [u8; 32],
    pub created_ms: u64,
    pub sealed_ms: Option<u64>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolPolicyPage {
    pub records: Vec<ToolPolicyRevisionSummary>,
    pub next: Option<u64>,
}

impl Instance {
    /// Append a complete policy declaration and seal it in the same transaction.
    /// The caller supplies the hash; this layer does not canonicalize or prove it.
    /// Rules have no runtime effect. Empty rules are allowed as metadata, never
    /// interpreted as permission. A stale revision cannot overwrite history.
    pub async fn record_tool_policy(
        &mut self,
        uid: u32,
        scope: &PreferenceScope,
        expected: u64,
        hash: [u8; 32],
        rules: &[ToolPolicyRule],
        now: u64,
    ) -> Result<u64> {
        if !valid_hash(&hash)
            || rules.len() > 128
            || rules
                .iter()
                .any(|r| !valid_id(&r.id) || r.target_hash.as_ref().is_some_and(|h| !valid_hash(h)))
            || rules.iter().map(|r| &r.id).collect::<BTreeSet<_>>().len() != rules.len()
        {
            return Err(StoreError::AuthorityTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, scope).await?;
        let (kind, id) = scope.parts();
        let current:i64=sqlx::query_scalar("SELECT coalesce(max(revision_no),0) FROM tool_policy_revision WHERE owner_id=? AND scope_kind=? AND scope_id=?")
            .bind(&owner).bind(kind).bind(id).fetch_one(&mut *tx).await?;
        if current != int(expected)? {
            return Err(StoreError::AuthorityTransition);
        }
        let next = current.checked_add(1).ok_or(StoreError::IntegerRange)?;
        let at = int(now)?;
        sqlx::query("INSERT INTO tool_policy_revision(owner_id,scope_kind,scope_id,revision_no,policy_hash,created_ms) VALUES(?,?,?,?,?,?)")
            .bind(&owner).bind(kind).bind(id).bind(next).bind(hash.as_slice()).bind(at).execute(&mut *tx).await?;
        for r in rules {
            sqlx::query("INSERT INTO tool_policy_rule(owner_id,scope_kind,scope_id,revision_no,rule_id,action,decision,target_hash) VALUES(?,?,?,?,?,?,?,?)")
                .bind(&owner).bind(kind).bind(id).bind(next).bind(&r.id).bind(r.action.as_str()).bind(r.decision.as_str())
                .bind(r.target_hash.as_ref().map(|h|h.as_slice())).execute(&mut *tx).await?;
        }
        sqlx::query("INSERT INTO tool_policy_seal(owner_id,scope_kind,scope_id,revision_no,sealed_ms) VALUES(?,?,?,?,?)")
            .bind(&owner).bind(kind).bind(id).bind(next).bind(at).execute(&mut *tx).await?;
        tx.commit().await?;
        uint(next)
    }

    /// Exact declaration, or latest if revision is None. A latest unsealed
    /// revision fails closed, instead of silently falling back to an old one.
    pub async fn read_tool_policy(
        &self,
        uid: u32,
        scope: &PreferenceScope,
        revision: Option<u64>,
    ) -> Result<Option<ToolPolicySnapshot>> {
        if revision == Some(0) {
            return Err(StoreError::AuthorityTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, scope).await?;
        let (kind, id) = scope.parts();
        let row:Option<(i64,Vec<u8>,i64,Option<i64>)>=sqlx::query_as("SELECT p.revision_no,p.policy_hash,p.created_ms,s.sealed_ms FROM tool_policy_revision p LEFT JOIN tool_policy_seal s USING(owner_id,scope_kind,scope_id,revision_no) WHERE p.owner_id=?1 AND p.scope_kind=?2 AND p.scope_id=?3 AND (?4 IS NULL OR p.revision_no=?4) ORDER BY p.revision_no DESC LIMIT 1")
            .bind(&owner).bind(kind).bind(id).bind(revision.map(int).transpose()?).fetch_optional(&mut *tx).await?;
        let Some((rev, hash, created, sealed)) = row else {
            tx.commit().await?;
            return Ok(None);
        };
        let sealed = sealed.ok_or(StoreError::AuthorityTransition)?;
        if rev <= 0 || sealed < created {
            return Err(StoreError::Integrity);
        }
        let rows:Vec<(String,String,String,Option<Vec<u8>>)>=sqlx::query_as("SELECT rule_id,action,decision,target_hash FROM tool_policy_rule WHERE owner_id=? AND scope_kind=? AND scope_id=? AND revision_no=? ORDER BY rule_id LIMIT 129")
            .bind(&owner).bind(kind).bind(id).bind(rev).fetch_all(&mut *tx).await?;
        if rows.len() > 128 {
            return Err(StoreError::Integrity);
        }
        let mut rules = Vec::new();
        for (id, action, decision, target) in rows {
            if !valid_id(&id) {
                return Err(StoreError::Integrity);
            }
            rules.push(ToolPolicyRule {
                id,
                action: ToolAction::parse(&action)?,
                decision: PolicyDecision::parse(&decision)?,
                target_hash: target.map(decode_hash).transpose()?,
            });
        }
        tx.commit().await?;
        Ok(Some(ToolPolicySnapshot {
            revision: uint(rev)?,
            policy_hash: decode_hash(hash)?,
            created_ms: uint(created)?,
            sealed_ms: uint(sealed)?,
            rules,
        }))
    }

    /// Historical declaration metadata, including unsealed rows from recovery.
    pub async fn list_tool_policy_revisions(
        &self,
        uid: u32,
        scope: &PreferenceScope,
        after: u64,
        limit: u32,
    ) -> Result<ToolPolicyPage> {
        if !(1..=64).contains(&limit) {
            return Err(StoreError::AuthorityTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, scope).await?;
        let (kind, id) = scope.parts();
        let rows:Vec<(i64,Vec<u8>,i64,Option<i64>)>=sqlx::query_as("SELECT p.revision_no,p.policy_hash,p.created_ms,s.sealed_ms FROM tool_policy_revision p LEFT JOIN tool_policy_seal s USING(owner_id,scope_kind,scope_id,revision_no) WHERE p.owner_id=? AND p.scope_kind=? AND p.scope_id=? AND p.revision_no>? ORDER BY p.revision_no LIMIT ?")
            .bind(&owner).bind(kind).bind(id).bind(int(after)?).bind(i64::from(limit)+1).fetch_all(&mut *tx).await?;
        let mut records = Vec::new();
        let mut prior = after;
        for (rev, hash, created, sealed) in rows {
            let rev = uint(rev)?;
            if prior.checked_add(1) != Some(rev) || sealed.is_some_and(|t| t < created) {
                return Err(StoreError::Integrity);
            }
            prior = rev;
            records.push(ToolPolicyRevisionSummary {
                revision: rev,
                policy_hash: decode_hash(hash)?,
                created_ms: uint(created)?,
                sealed_ms: sealed.map(uint).transpose()?,
            });
        }
        let next = if records.len() > limit as usize {
            let _ = records.pop();
            Some(records.last().ok_or(StoreError::Integrity)?.revision)
        } else {
            None
        };
        tx.commit().await?;
        Ok(ToolPolicyPage { records, next })
    }
}
