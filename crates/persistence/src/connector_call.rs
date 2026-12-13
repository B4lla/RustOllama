//! Offline connector review and single-use dispatch-intent journal.
//! No adapter, authenticated approval, credential access, or execution ticket.
use crate::cas_metadata::{decode_hash, valid_id};
use crate::effective_tool_policy::evaluate_on;
use crate::scheduled_jobs::{int, owner, uint};
use crate::tool_arguments::validate_tool_arguments;
use crate::tool_intent_metadata::{exact_intent, validate_intent};
use crate::{
    CasNamespace, CasObject, CatalogKey, ConnectorEnvironment, DeclaredDecision, Instance,
    PolicyDecision, PreferenceScope, Result, ReviewReadiness, StoreError, ToolAction, ToolDecision,
    ToolIntent,
};
use ai_domain::{ProjectId, SessionId, WorkspaceId};
use sqlx::{Sqlite, Transaction};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectorCallSpec {
    pub catalog: CatalogKey,
    pub activation_version: u64,
    pub exposure_version: u64,
    pub environment: ConnectorEnvironment,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Candidate {
    spec: ConnectorCallSpec,
    scope: PreferenceScope,
    object: String,
    hash: [u8; 32],
    bytes: u64,
    action: ToolAction,
}
fn env(s: &str) -> Result<ConnectorEnvironment> {
    match s {
        "development" => Ok(ConnectorEnvironment::Development),
        "test" => Ok(ConnectorEnvironment::Test),
        "production" => Ok(ConnectorEnvironment::Production),
        _ => Err(StoreError::Integrity),
    }
}
fn scope(kind: i64, id: &str) -> Result<PreferenceScope> {
    match kind {
        0 if id == "global" => Ok(PreferenceScope::Global),
        1 => Ok(PreferenceScope::Workspace(
            WorkspaceId::parse(id).map_err(|_| StoreError::Integrity)?,
        )),
        2 => Ok(PreferenceScope::Project(
            ProjectId::parse(id).map_err(|_| StoreError::Integrity)?,
        )),
        _ => Err(StoreError::Integrity),
    }
}
async fn candidate_on(
    tx: &mut Transaction<'_, Sqlite>,
    owner: &str,
    session: &SessionId,
    key: &CatalogKey,
    tool: &str,
    now: u64,
) -> Result<Candidate> {
    if !valid_id(&key.account.installation)
        || !valid_id(&key.account.account)
        || !valid_id(tool)
        || key.account.epoch == 0
        || key.revision == 0
    {
        return Err(StoreError::AuthorityTransition);
    }
    let a = &key.account;
    let at = int(now)?;
    let row:Option<(i64,i64,String,i64,String,String,Vec<u8>,i64,String)>=sqlx::query_as(
        "SELECT v.version_no,e.version_no,a.environment,p.scope_kind,p.scope_id,p.object_ref,p.schema_hash,p.bytes,t.action FROM connector_schema_binding p JOIN connector_tool t USING(owner_id,installation_id,account_id,epoch,catalog_no,tool_id) JOIN connector_catalog_revision c USING(owner_id,installation_id,account_id,epoch,catalog_no) JOIN connector_catalog_seal z USING(owner_id,installation_id,account_id,epoch,catalog_no) JOIN connector_account a USING(owner_id,installation_id,account_id,epoch) JOIN extension_installation x USING(owner_id,installation_id) JOIN extension_activation v USING(owner_id,installation_id) JOIN owner_preference_scope source ON source.owner_id=x.owner_id AND source.kind=x.scope_kind AND source.id=x.scope_id JOIN owner_preference_scope target ON target.owner_id=x.owner_id AND target.kind=3 AND target.id=?1 JOIN tool_exposure_revision e ON e.owner_id=p.owner_id AND e.scope_kind=3 AND e.scope_id=target.id AND e.installation_id=p.installation_id AND e.account_id=p.account_id AND e.epoch=p.epoch AND e.catalog_no=p.catalog_no AND e.tool_id=p.tool_id JOIN cas_ref r ON r.owner_id=p.owner_id AND r.scope_kind=p.scope_kind AND r.scope_id=p.scope_id AND r.namespace=p.namespace AND r.object_id=p.object_ref AND r.blob_hash=p.schema_hash WHERE p.owner_id=?2 AND p.installation_id=?3 AND p.account_id=?4 AND p.epoch=?5 AND p.catalog_no=?6 AND p.tool_id=?7 AND t.schema_hash=p.schema_hash AND a.revoked_ms IS NULL AND x.retired_ms IS NULL AND r.deleted_ms IS NULL AND source.live=1 AND target.live=1 AND (x.scope_kind=0 OR (x.scope_kind=1 AND x.scope_id=target.workspace_id) OR (x.scope_kind=2 AND x.scope_id=target.project_id)) AND v.revision_no=c.installation_revision AND v.version_no=(SELECT max(q.version_no) FROM extension_activation q WHERE q.owner_id=v.owner_id AND q.installation_id=v.installation_id) AND c.catalog_no=(SELECT max(q.catalog_no) FROM connector_catalog_revision q WHERE q.owner_id=c.owner_id AND q.installation_id=c.installation_id AND q.account_id=c.account_id AND q.epoch=c.epoch) AND e.mode IN ('on_demand','always_exposed') AND e.version_no=(SELECT max(q.version_no) FROM tool_exposure_revision q WHERE q.owner_id=e.owner_id AND q.scope_kind=e.scope_kind AND q.scope_id=e.scope_id AND q.installation_id=e.installation_id AND q.account_id=e.account_id AND q.epoch=e.epoch AND q.catalog_no=e.catalog_no AND q.tool_id=e.tool_id) AND a.bound_ms<=?8 AND z.sealed_ms<=?8 AND v.recorded_ms<=?8 AND e.recorded_ms<=?8 AND p.created_ms<=?8 AND c.expires_ms>?8")
        .bind(session.as_str()).bind(owner).bind(&a.installation).bind(&a.account).bind(int(a.epoch)?).bind(int(key.revision)?).bind(tool).bind(at).fetch_optional(&mut **tx).await?;
    let (activation, exposure, environment, kind, id, object, hash, bytes, action) =
        row.ok_or(StoreError::AuthorityTransition)?;
    if activation <= 0 || exposure <= 0 || bytes <= 0 || bytes > 65536 || !valid_id(&object) {
        return Err(StoreError::Integrity);
    }
    Ok(Candidate {
        spec: ConnectorCallSpec {
            catalog: key.clone(),
            activation_version: uint(activation)?,
            exposure_version: uint(exposure)?,
            environment: env(&environment)?,
        },
        scope: scope(kind, &id)?,
        object,
        hash: decode_hash(hash)?,
        bytes: uint(bytes)?,
        action: ToolAction::parse(&action)?,
    })
}
async fn exact_binding(
    tx: &mut Transaction<'_, Sqlite>,
    owner: &str,
    d: &ToolIntent,
    spec: &ConnectorCallSpec,
) -> Result<bool> {
    let a = &spec.catalog.account;
    let n:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM connector_call_binding WHERE owner_id=? AND call_id=? AND installation_id=? AND account_id=? AND epoch=? AND catalog_no=? AND tool_id=? AND activation_version=? AND exposure_version=? AND environment=? AND profile=1)")
        .bind(owner).bind(&d.call_id).bind(&a.installation).bind(&a.account).bind(int(a.epoch)?).bind(int(spec.catalog.revision)?).bind(&d.tool_id)
        .bind(int(spec.activation_version)?).bind(int(spec.exposure_version)?).bind(spec.environment.as_str()).fetch_one(&mut **tx).await?;
    Ok(n == 1)
}
fn check_candidate(d: &ToolIntent, spec: &ConnectorCallSpec, c: &Candidate) -> Result<()> {
    if d.account_epoch != Some(spec.catalog.account.epoch)
        || d.schema_hash != c.hash
        || d.action != c.action
        || &c.spec != spec
    {
        return Err(StoreError::AuthorityTransition);
    }
    Ok(())
}
pub(super) async fn checked_payload(
    db: &Instance,
    uid: u32,
    d: &ToolIntent,
    spec: &ConnectorCallSpec,
    args: &str,
    now: u64,
) -> Result<(String, Candidate)> {
    validate_intent(d)?;
    if now < d.created_ms || now >= d.deadline_ms {
        return Err(StoreError::AuthorityTransition);
    }
    let mut tx = db.pool.begin().await?;
    let owner_id = owner(&mut tx, uid, &PreferenceScope::Session(d.session.clone())).await?;
    let c = candidate_on(
        &mut tx,
        &owner_id,
        &d.session,
        &spec.catalog,
        &d.tool_id,
        now,
    )
    .await?;
    check_candidate(d, spec, &c)?;
    tx.commit().await?;
    let bytes = db
        .read_cas_bytes(
            uid,
            &c.scope,
            &CasObject {
                namespace: CasNamespace::Artifact,
                id: c.object.clone(),
            },
            c.hash,
            c.bytes,
        )
        .await?;
    if bytes.len() as u64 != c.bytes {
        return Err(StoreError::Integrity);
    }
    let schema = std::str::from_utf8(&bytes).map_err(|_| StoreError::AuthorityTransition)?;
    if validate_tool_arguments(schema, args)? != d.args_hash {
        return Err(StoreError::AuthorityTransition);
    }
    Ok((owner_id, c))
}
async fn check_policy(
    tx: &mut Transaction<'_, Sqlite>,
    uid: u32,
    d: &ToolIntent,
    now: u64,
) -> Result<ReviewReadiness> {
    let p = evaluate_on(tx, uid, &d.session, d.action, d.target_hash, now).await?;
    Ok(if p.decision == PolicyDecision::Deny {
        ReviewReadiness::Denied
    } else if p.hash != d.policy_hash || p.workspace_revision != d.workspace_revision {
        ReviewReadiness::Stale
    } else {
        ReviewReadiness::AwaitingDecision
    })
}
pub(super) async fn active_review(
    tx: &mut Transaction<'_, Sqlite>,
    uid: u32,
    owner: &str,
    d: &ToolIntent,
    spec: &ConnectorCallSpec,
    c: &Candidate,
    now: u64,
) -> Result<(ReviewReadiness, Option<String>)> {
    if !exact_intent(tx, owner, d).await? || !exact_binding(tx, owner, d, spec).await? {
        return Err(StoreError::AuthorityTransition);
    }
    let row:(String,String,i64,Option<String>,Option<String>,Option<i64>,Option<i64>)=sqlx::query_as("SELECT s.state,r.state,r.last_ms,a.approval_id,a.decision,a.issued_ms,a.expires_ms FROM tool_call_intent i JOIN tool_call_status s USING(owner_id,call_id) JOIN run r ON r.owner_id=i.owner_id AND r.run_id=i.run_id LEFT JOIN tool_approval a USING(owner_id,call_id) WHERE i.owner_id=? AND i.call_id=?")
        .bind(owner).bind(&d.call_id).fetch_one(&mut **tx).await?;
    let (state, run, last, approval, decision, issued, expires) = row;
    let at = int(now)?;
    if state != "pending"
        || matches!(
            run.as_str(),
            "completed" | "failed" | "cancelled" | "interrupted"
        )
    {
        return Ok((ReviewReadiness::Terminal, None));
    }
    if now < d.created_ms || last > at || issued.is_some_and(|n| n > at) {
        return Err(StoreError::AuthorityTransition);
    }
    if now >= d.deadline_ms || expires.is_some_and(|n| n <= at) {
        return Ok((ReviewReadiness::Expired, None));
    }
    let current = candidate_on(tx, owner, &d.session, &spec.catalog, &d.tool_id, now).await?;
    if &current != c {
        return Ok((ReviewReadiness::Stale, None));
    }
    let p = check_policy(tx, uid, d, now).await?;
    if p != ReviewReadiness::AwaitingDecision {
        return Ok((p, None));
    }
    match (approval, decision.as_deref(), issued, expires) {
        (None, None, None, None) => Ok((ReviewReadiness::AwaitingDecision, None)),
        (Some(id), Some("approved"), Some(i), Some(e)) if i <= at && at < e => {
            Ok((ReviewReadiness::DeclaredApproval, Some(id)))
        }
        _ => Err(StoreError::Integrity),
    }
}
impl Instance {
    /// Resolve the exact current physical schema/exposure identity for review.
    /// This is not authorization and does not read argument or schema bodies.
    pub async fn current_connector_call_spec(
        &self,
        uid: u32,
        session: &SessionId,
        key: &CatalogKey,
        tool: &str,
        now: u64,
    ) -> Result<ConnectorCallSpec> {
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Session(session.clone())).await?;
        let c = candidate_on(&mut tx, &owner, session, key, tool, now).await?;
        tx.commit().await?;
        Ok(c.spec)
    }
    /// Exact argument bytes remain in caller memory, only the digest is stored.
    /// Intent and connector binding are committed atomically. No dispatch.
    pub async fn record_connector_tool_intent(
        &mut self,
        uid: u32,
        d: &ToolIntent,
        spec: &ConnectorCallSpec,
        args: &str,
    ) -> Result<bool> {
        let (owner_id, c) = checked_payload(self, uid, d, spec, args, d.created_ms).await?;
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Session(d.session.clone())).await?;
        if owner != owner_id
            || candidate_on(
                &mut tx,
                &owner,
                &d.session,
                &spec.catalog,
                &d.tool_id,
                d.created_ms,
            )
            .await?
                != c
            || check_policy(&mut tx, uid, d, d.created_ms).await?
                != ReviewReadiness::AwaitingDecision
        {
            return Err(StoreError::AuthorityTransition);
        }
        if exact_intent(&mut tx, &owner, d).await? {
            if !exact_binding(&mut tx, &owner, d, spec).await? {
                return Err(StoreError::AuthorityTransition);
            }
            tx.commit().await?;
            return Ok(false);
        }
        sqlx::query("INSERT INTO tool_call_intent(owner_id,call_id,run_id,session_id,idempotency_key,tool_id,action,schema_hash,args_hash,target_hash,effective_policy_hash,workspace_revision_hash,account_epoch,created_ms,deadline_ms) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)")
            .bind(&owner).bind(&d.call_id).bind(d.run.as_str()).bind(d.session.as_str()).bind(&d.idempotency_key).bind(&d.tool_id).bind(d.action.as_str())
            .bind(d.schema_hash.as_slice()).bind(d.args_hash.as_slice()).bind(d.target_hash.as_slice()).bind(d.policy_hash.as_slice()).bind(d.workspace_revision.as_ref().map(|h|h.as_slice())).bind(d.account_epoch.map(int).transpose()?).bind(int(d.created_ms)?).bind(int(d.deadline_ms)?).execute(&mut *tx).await?;
        let a = &spec.catalog.account;
        sqlx::query("INSERT INTO connector_call_binding(owner_id,call_id,installation_id,account_id,epoch,catalog_no,tool_id,activation_version,exposure_version,environment,profile) VALUES(?,?,?,?,?,?,?,?,?,?,1)")
            .bind(&owner).bind(&d.call_id).bind(&a.installation).bind(&a.account).bind(int(a.epoch)?).bind(int(spec.catalog.revision)?).bind(&d.tool_id).bind(int(spec.activation_version)?).bind(int(spec.exposure_version)?).bind(spec.environment.as_str()).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(true)
    }
    /// A declaration only, not an authenticated user decision.
    pub async fn record_connector_tool_decision(
        &mut self,
        uid: u32,
        d: &ToolIntent,
        spec: &ConnectorCallSpec,
        args: &str,
        review: &ToolDecision,
    ) -> Result<()> {
        if !valid_id(&review.approval_id)
            || !valid_id(&review.actor_ref)
            || review.issued_ms < d.created_ms
            || review.expires_ms > d.deadline_ms
            || review.expires_ms <= review.issued_ms
            || review.expires_ms - review.issued_ms > 300000
        {
            return Err(StoreError::AuthorityTransition);
        }
        let (owner_id, c) = checked_payload(self, uid, d, spec, args, review.issued_ms).await?;
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Session(d.session.clone())).await?;
        if owner != owner_id
            || active_review(&mut tx, uid, &owner, d, spec, &c, review.issued_ms)
                .await?
                .0
                != ReviewReadiness::AwaitingDecision
        {
            return Err(StoreError::AuthorityTransition);
        }
        sqlx::query("INSERT INTO tool_approval(owner_id,approval_id,call_id,actor_ref,decision,issued_ms,expires_ms) VALUES(?,?,?,?,?,?,?)")
            .bind(&owner).bind(&review.approval_id).bind(&d.call_id).bind(&review.actor_ref).bind(match review.decision{DeclaredDecision::Approved=>"approved",DeclaredDecision::Denied=>"denied"}).bind(int(review.issued_ms)?).bind(int(review.expires_ms)?).execute(&mut *tx).await?;
        if review.decision == DeclaredDecision::Denied {
            sqlx::query("INSERT INTO tool_call_event(owner_id,call_id,seq,state,recorded_ms) VALUES(?,?,1,'denied',?)").bind(&owner).bind(&d.call_id).bind(int(review.issued_ms)?).execute(&mut *tx).await?;
        }
        tx.commit().await?;
        Ok(())
    }
    /// Consume the exact declared approval once by recording dispatch_intent.
    /// This is only an offline reservation marker. No executable token or
    /// adapter is returned, and no effect may be inferred. Recovery must
    /// quarantine as unknown, never retry. A caller must not dispatch based on
    /// this declaration; authenticated authority remains a separate gate.
    pub async fn reserve_connector_dispatch(
        &mut self,
        uid: u32,
        d: &ToolIntent,
        spec: &ConnectorCallSpec,
        args: &str,
        approval_id: &str,
        now: u64,
    ) -> Result<()> {
        if !valid_id(approval_id) {
            return Err(StoreError::AuthorityTransition);
        }
        let (owner_id, c) = checked_payload(self, uid, d, spec, args, now).await?;
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Session(d.session.clone())).await?;
        if owner != owner_id {
            return Err(StoreError::AuthorityTransition);
        }
        let (state, approval) = active_review(&mut tx, uid, &owner, d, spec, &c, now).await?;
        if state != ReviewReadiness::DeclaredApproval || approval.as_deref() != Some(approval_id) {
            return Err(StoreError::AuthorityTransition);
        }
        sqlx::query("INSERT INTO tool_call_event(owner_id,call_id,seq,state,recorded_ms,approval_id) VALUES(?,?,1,'dispatch_intent',?,?)")
            .bind(&owner).bind(&d.call_id).bind(int(now)?).bind(approval_id).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(())
    }
}
