//! Offline local-only context materialization, not a provider prompt or grant.
//! No plaintext is persisted by this reader or included in Debug/serde.
use crate::cas_metadata::{decode_hash, valid_hash, valid_id};
use crate::revision_metadata::current_workspace_snapshot_on;
use crate::scheduled_jobs::{int, owner, uint};
use crate::{
    CasNamespace, CasObject, ContextCategory, ContextConfidentiality, Instance,
    MAX_CAS_INLINE_BYTES, PreferenceScope, Result, StoreError, TokenObservation, WorkspaceSnapshot,
};
use ai_domain::SessionId;
use sha2::{Digest, Sha256};
use sqlx::{Sqlite, Transaction};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ContextPayloadLimits {
    pub max_item_bytes: u64,
    pub max_total_bytes: u64,
    /// Sum of full attachment source reads (conservative, counts duplicates).
    pub max_attachment_source_bytes: u64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ContextRenderBinding {
    pub model_hash: [u8; 32],
    pub tokenizer_hash: [u8; 32],
    pub template_tools_hash: [u8; 32],
}
/// Deliberately not Debug, Clone or Serialize: contains local plaintext.
pub struct ContextPayloadItem {
    pub id: String,
    pub origin_ref: String,
    pub category: ContextCategory,
    pub confidentiality: ContextConfidentiality,
    pub pinned: bool,
    pub critical: bool,
    pub content_hash: [u8; 32],
    text: String,
}
impl ContextPayloadItem {
    pub fn text(&self) -> &str {
        &self.text
    }
}
pub struct ContextPayload {
    revision: u64,
    snapshot_hash: [u8; 32],
    workspace: Option<WorkspaceSnapshot>,
    binding: ContextRenderBinding,
    available_tokens: u64,
    total_tokens: TokenObservation,
    prompt_hash: [u8; 32],
    items: Vec<ContextPayloadItem>,
}
impl ContextPayload {
    pub fn revision(&self) -> u64 {
        self.revision
    }
    pub fn snapshot_hash(&self) -> [u8; 32] {
        self.snapshot_hash
    }
    pub fn workspace(&self) -> Option<&WorkspaceSnapshot> {
        self.workspace.as_ref()
    }
    pub fn binding(&self) -> ContextRenderBinding {
        self.binding
    }
    pub fn available_tokens(&self) -> u64 {
        self.available_tokens
    }
    pub fn total_tokens(&self) -> TokenObservation {
        self.total_tokens
    }
    pub fn items(&self) -> &[ContextPayloadItem] {
        &self.items
    }

    /// Compare a trusted host's actual rendered bytes and observed count
    /// with the sealed receipt. No tokenizer, renderer or authentication is
    /// provided here. Matching a receipt does not prove that the renderer
    /// used these items or authorize sending the prompt to any provider.
    pub fn check_rendered_receipt(
        &self,
        binding: ContextRenderBinding,
        rendered: &[u8],
        observed: TokenObservation,
        max_rendered_bytes: u64,
    ) -> Result<u64> {
        if max_rendered_bytes == 0
            || max_rendered_bytes > MAX_CAS_INLINE_BYTES
            || rendered.len() as u64 > max_rendered_bytes
        {
            return Err(StoreError::CasLimit);
        }
        let hash: [u8; 32] = Sha256::digest(rendered).into();
        if binding != self.binding || hash != self.prompt_hash {
            return Err(StoreError::ContextTransition);
        }
        match (self.total_tokens, observed) {
            (TokenObservation::Measured(expected), TokenObservation::Measured(actual))
                if expected == actual && actual <= self.available_tokens =>
            {
                Ok(self.available_tokens - actual)
            }
            _ => Err(StoreError::ContextTransition),
        }
    }
}

async fn workspace_on(
    tx: &mut Transaction<'_, Sqlite>,
    owner: &str,
    scope: &PreferenceScope,
) -> Result<Option<WorkspaceSnapshot>> {
    let (kind, id) = scope.parts();
    let workspace:Option<String>=sqlx::query_scalar("SELECT workspace_id FROM owner_preference_scope WHERE owner_id=? AND kind=? AND id=? AND live=1")
        .bind(owner).bind(kind).bind(id).fetch_one(&mut **tx).await?;
    let snapshot = current_workspace_snapshot_on(tx, owner, scope).await?;
    if snapshot.as_ref().map(|s| s.workspace_id.as_str()) != workspace.as_deref() {
        return Err(StoreError::ContextTransition);
    }
    Ok(snapshot)
}
type MemberRow = (
    i64,
    String,
    String,
    String,
    String,
    Vec<u8>,
    i64,
    String,
    i64,
    i64,
    Option<i64>,
);
impl Instance {
    /// Resolve latest sealed context, in exact membership order, using only
    /// live same-session CAS and the dedicated attachment lineage consumer.
    /// Preflight every byte budget before reading; no partial payload,
    /// silent truncation, fallback or provider call. Host owns the lease.
    pub async fn read_context_payload(
        &self,
        uid: u32,
        session: &SessionId,
        revision: u64,
        expected_snapshot: [u8; 32],
        expected_workspace: Option<&WorkspaceSnapshot>,
        limits: ContextPayloadLimits,
    ) -> Result<ContextPayload> {
        if revision == 0 || !valid_hash(&expected_snapshot) {
            return Err(StoreError::ContextTransition);
        }
        if limits.max_item_bytes == 0
            || limits.max_total_bytes == 0
            || limits.max_item_bytes > limits.max_total_bytes
            || limits.max_total_bytes > MAX_CAS_INLINE_BYTES
        {
            return Err(StoreError::CasLimit);
        }
        let scope = PreferenceScope::Session(session.clone());
        let mut tx = self.pool.begin().await?;
        let owner_id = owner(&mut tx, uid, &scope).await?;
        let workspace = workspace_on(&mut tx, &owner_id, &scope).await?;
        if workspace.as_ref() != expected_workspace {
            return Err(StoreError::ContextTransition);
        }
        let row:Option<(Vec<u8>,Vec<u8>,Vec<u8>,Vec<u8>,i64,i64,i64,Vec<u8>,Option<i64>,String)>=sqlx::query_as(
            "SELECT r.snapshot_hash,r.model_hash,r.tokenizer_hash,r.template_tools_hash,r.window_tokens,r.output_reserve,r.margin,z.prompt_hash,z.total_tokens,z.observation FROM context_revision r JOIN context_receipt z USING(owner_id,session_id,revision_no) WHERE r.owner_id=? AND r.session_id=? AND r.revision_no=? AND r.revision_no=(SELECT max(p.revision_no) FROM context_revision p WHERE p.owner_id=r.owner_id AND p.session_id=r.session_id)")
            .bind(&owner_id).bind(session.as_str()).bind(int(revision)?).fetch_optional(&mut *tx).await?;
        let (
            snapshot,
            model,
            tokenizer,
            template,
            window,
            reserve,
            margin,
            prompt,
            total,
            observation,
        ) = row.ok_or(StoreError::ContextTransition)?;
        if decode_hash(snapshot)? != expected_snapshot {
            return Err(StoreError::ContextTransition);
        }
        let binding = ContextRenderBinding {
            model_hash: decode_hash(model)?,
            tokenizer_hash: decode_hash(tokenizer)?,
            template_tools_hash: decode_hash(template)?,
        };
        let prompt_hash = decode_hash(prompt)?;
        if ![
            binding.model_hash,
            binding.tokenizer_hash,
            binding.template_tools_hash,
            prompt_hash,
        ]
        .iter()
        .all(valid_hash)
        {
            return Err(StoreError::Integrity);
        }
        let margin = uint(margin)?;
        let available_tokens = uint(window)?
            .checked_sub(uint(reserve)?)
            .and_then(|v| v.checked_sub(margin))
            .filter(|v| *v > 0)
            .ok_or(StoreError::Integrity)?;
        let total_tokens = TokenObservation::parse(&observation, total)?;
        let rows:Vec<MemberRow>=sqlx::query_as("SELECT m.ordinal,i.item_id,i.origin_ref,i.category,i.content_ref,i.content_hash,i.bytes,i.confidentiality,m.pinned,i.critical,a.source_bytes FROM context_revision_item m JOIN context_item i USING(owner_id,session_id,item_id) LEFT JOIN context_attachment_current a ON a.owner_id=i.owner_id AND a.session_id=i.session_id AND a.item_id=i.item_id WHERE m.owner_id=? AND m.session_id=? AND m.revision_no=? ORDER BY m.ordinal LIMIT 513")
            .bind(&owner_id).bind(session.as_str()).bind(int(revision)?).fetch_all(&mut *tx).await?;
        if rows.len() > 512 {
            return Err(StoreError::Integrity);
        }
        crate::delegation_context::check_delegated_context_on(
            &mut tx, &owner_id, session, revision,
        )
        .await?;
        let mut total_bytes = 0u64;
        let mut source_bytes = 0u64;
        for (
            index,
            (ordinal, id, origin, category, reference, hash, bytes, conf, pinned, critical, source),
        ) in rows.iter().enumerate()
        {
            if *ordinal != index as i64 + 1
                || !valid_id(id)
                || !valid_id(origin)
                || !valid_id(reference)
                || !matches!(*pinned, 0 | 1)
                || !matches!(*critical, 0 | 1)
            {
                return Err(StoreError::Integrity);
            }
            let h = decode_hash(hash.clone())?;
            if !valid_hash(&h) {
                return Err(StoreError::Integrity);
            }
            ContextCategory::parse(category)?;
            ContextConfidentiality::parse(conf)?;
            let n = uint(*bytes)?;
            total_bytes = total_bytes.checked_add(n).ok_or(StoreError::CasLimit)?;
            if n == 0 || n > limits.max_item_bytes || total_bytes > limits.max_total_bytes {
                return Err(StoreError::CasLimit);
            }
            if category == "attachment" {
                let s = uint(source.ok_or(StoreError::ContextTransition)?)?;
                source_bytes = source_bytes.checked_add(s).ok_or(StoreError::CasLimit)?;
                if s > MAX_CAS_INLINE_BYTES || source_bytes > limits.max_attachment_source_bytes {
                    return Err(StoreError::CasLimit);
                }
            } else if source.is_some() {
                return Err(StoreError::Integrity);
            }
        }
        tx.commit().await?;
        let mut items = Vec::with_capacity(rows.len());
        for (_, id, origin_ref, category, reference, hash, bytes, conf, pinned, critical, source) in
            rows
        {
            let category = ContextCategory::parse(&category)?;
            let confidentiality = ContextConfidentiality::parse(&conf)?;
            let content_hash = decode_hash(hash)?;
            let bytes = uint(bytes)?;
            let text = if category == ContextCategory::Attachment {
                self.read_context_attachment(
                    uid,
                    session,
                    revision,
                    &id,
                    uint(source.ok_or(StoreError::ContextTransition)?)?,
                    bytes,
                )
                .await?
            } else {
                let data = self
                    .read_cas_bytes(
                        uid,
                        &scope,
                        &CasObject {
                            namespace: CasNamespace::Artifact,
                            id: reference,
                        },
                        content_hash,
                        bytes,
                    )
                    .await?;
                String::from_utf8(data).map_err(|_| StoreError::ContextTransition)?
            };
            let actual: [u8; 32] = Sha256::digest(text.as_bytes()).into();
            if text.len() as u64 != bytes || actual != content_hash {
                return Err(StoreError::ContextTransition);
            }
            items.push(ContextPayloadItem {
                id,
                origin_ref,
                category,
                confidentiality,
                pinned: pinned == 1,
                critical: critical == 1,
                content_hash,
                text,
            });
        }
        // Recheck head, workspace identity and all attachment eligibility in
        // a single read transaction after physical reads. No guarantee
        // after return; caller must not treat a cached payload as authority.
        let mut tx = self.pool.begin().await?;
        let current_owner = owner(&mut tx, uid, &scope).await?;
        let current:Option<Vec<u8>>=sqlx::query_scalar("SELECT r.snapshot_hash FROM context_revision r JOIN context_receipt z USING(owner_id,session_id,revision_no) WHERE r.owner_id=? AND r.session_id=? AND r.revision_no=? AND r.revision_no=(SELECT max(p.revision_no) FROM context_revision p WHERE p.owner_id=r.owner_id AND p.session_id=r.session_id)")
            .bind(&current_owner).bind(session.as_str()).bind(int(revision)?).fetch_optional(&mut *tx).await?;
        let invalid:i64=sqlx::query_scalar("SELECT count(*) FROM context_revision_item m JOIN context_item i USING(owner_id,session_id,item_id) WHERE m.owner_id=? AND m.session_id=? AND m.revision_no=? AND i.category='attachment' AND NOT EXISTS(SELECT 1 FROM context_attachment_current a WHERE a.owner_id=i.owner_id AND a.session_id=i.session_id AND a.item_id=i.item_id)")
            .bind(&current_owner).bind(session.as_str()).bind(int(revision)?).fetch_one(&mut *tx).await?;
        crate::delegation_context::check_delegated_context_on(
            &mut tx,
            &current_owner,
            session,
            revision,
        )
        .await?;
        if current_owner != owner_id
            || current.as_deref() != Some(expected_snapshot.as_slice())
            || invalid != 0
            || workspace_on(&mut tx, &current_owner, &scope).await? != workspace
        {
            return Err(StoreError::ContextTransition);
        }
        tx.commit().await?;
        Ok(ContextPayload {
            revision,
            snapshot_hash: expected_snapshot,
            workspace,
            binding,
            available_tokens,
            total_tokens,
            prompt_hash,
            items,
        })
    }
}
