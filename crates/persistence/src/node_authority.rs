//! F19e reviewed durable identity and workspace grant receipts.
//! Trusted local host adapter only. No TLS, vault, pairing-code verifier,
//! authenticated identity or permission to expose network/credential APIs.
use crate::cas_metadata::{decode_hash, valid_hash, valid_id};
use crate::scheduled_jobs::{int, owner, uint};
use crate::{
    CasPhysicalLimits, Instance, NodeKey, PreferenceScope, ReceiveChunk, Result, SnapshotDraft,
    StoreError, WorkspaceReceiveLimits, WorkspaceReceiveOffer, WorkspaceRootFence,
};
use ai_domain::ProjectId;
use sha2::{Digest, Sha256};
use sqlx::{Row, Sqlite, Transaction};

const MAX_TTL: u64 = 300_000;
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairingChallenge {
    pub id: String,
    pub node_id: String,
    pub expected_epoch: u64,
    pub spki_hash: [u8; 32],
    /// Hash of a high-entropy host challenge, never the short human code.
    pub challenge_hash: [u8; 32],
    pub created_ms: u64,
    pub expires_ms: u64,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairingReview {
    pub actor_ref: String,
    pub presented_spki: [u8; 32],
    pub presented_challenge: [u8; 32],
    pub evidence_hash: [u8; 32],
    pub verified_out_of_band: bool,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PairingOutcome {
    Pending,
    Confirmed(NodeKey),
    Rejected,
    Cancelled,
    Expired,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairingRecord {
    pub challenge: PairingChallenge,
    pub outcome: PairingOutcome,
    pub recorded_ms: Option<u64>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemoteWorkspaceDirection {
    Export,
    Stage,
}
impl RemoteWorkspaceDirection {
    fn name(self) -> &'static str {
        match self {
            Self::Export => "export",
            Self::Stage => "stage",
        }
    }
    fn parse(s: &str) -> Result<Self> {
        match s {
            "export" => Ok(Self::Export),
            "stage" => Ok(Self::Stage),
            _ => Err(StoreError::Integrity),
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteWorkspaceGrantDraft {
    pub id: String,
    pub direction: RemoteWorkspaceDirection,
    pub channel_hash: [u8; 32],
    pub approval_hash: [u8; 32],
    pub actor_ref: String,
    pub max_calls: u32,
    pub max_bytes: u64,
    pub expires_ms: u64,
}
/// Nonsecret exact reference, not a bearer token. Knowing this value grants
/// nothing; each use checks the trusted host's independent peer identity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteWorkspaceGrant {
    pub draft: RemoteWorkspaceGrantDraft,
    pub project: ProjectId,
    pub snapshot_id: String,
    pub node: NodeKey,
    pub plan_hash: [u8; 32],
    pub manifest_bytes: u64,
    pub issued_ms: u64,
    pub digest: [u8; 32],
}
/// Identity supplied by the future authenticated transport, never parsed
/// from the peer's message. This type cannot establish authentication.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteWorkspacePeer {
    pub node: NodeKey,
    pub spki_hash: [u8; 32],
    pub channel_hash: [u8; 32],
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteWorkspaceClaim {
    pub sequence: u64,
    pub ordinal: u64,
    pub index: u64,
    pub chunk_hash: [u8; 32],
    pub bytes: u64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemoteWorkspaceClaimOutcome {
    Completed,
    Failed,
}
impl RemoteWorkspaceClaimOutcome {
    fn name(self) -> &'static str {
        match self {
            Self::Completed => "completed",
            Self::Failed => "failed",
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteWorkspaceGrantStatus {
    pub grant: RemoteWorkspaceGrant,
    pub usable: bool,
    pub revoked_ms: Option<u64>,
    pub used_calls: u64,
    pub used_bytes: u64,
    /// An unresolved claim may have had effects. Do not retry automatically.
    pub unresolved: Option<RemoteWorkspaceClaim>,
}
fn ttl(now: u64, end: u64) -> bool {
    end.checked_sub(now)
        .is_some_and(|n| (1..=MAX_TTL).contains(&n))
}
fn field(h: &mut Sha256, s: &str) {
    h.update((s.len() as u64).to_be_bytes());
    h.update(s.as_bytes());
}
fn challenge_ok(c: &PairingChallenge) -> bool {
    valid_id(&c.id)
        && valid_id(&c.node_id)
        && valid_hash(&c.spki_hash)
        && valid_hash(&c.challenge_hash)
        && ttl(c.created_ms, c.expires_ms)
}
async fn pairing_on(
    tx: &mut Transaction<'_, Sqlite>,
    owner: &str,
    id: &str,
) -> Result<PairingRecord> {
    let row=sqlx::query("SELECT c.node_id,c.expected_epoch,c.spki_hash,c.challenge_hash,c.created_ms,c.expires_ms,d.outcome,d.epoch,d.recorded_ms FROM node_pairing_challenge c LEFT JOIN node_pairing_decision d USING(owner_id,challenge_id) WHERE c.owner_id=? AND c.challenge_id=?")
        .bind(owner).bind(id).fetch_optional(&mut **tx).await?.ok_or(StoreError::NodeTransition)?;
    let c = PairingChallenge {
        id: id.into(),
        node_id: row.try_get("node_id")?,
        expected_epoch: uint(row.try_get("expected_epoch")?)?,
        spki_hash: decode_hash(row.try_get("spki_hash")?)?,
        challenge_hash: decode_hash(row.try_get("challenge_hash")?)?,
        created_ms: uint(row.try_get("created_ms")?)?,
        expires_ms: uint(row.try_get("expires_ms")?)?,
    };
    let epoch: Option<i64> = row.try_get("epoch")?;
    let at: Option<i64> = row.try_get("recorded_ms")?;
    let outcome = match (
        row.try_get::<Option<String>, _>("outcome")?.as_deref(),
        epoch,
        at,
    ) {
        (None, None, None) => PairingOutcome::Pending,
        (Some("confirmed"), Some(e), Some(_)) => PairingOutcome::Confirmed(NodeKey {
            id: c.node_id.clone(),
            epoch: uint(e)?,
        }),
        (Some("rejected"), None, Some(_)) => PairingOutcome::Rejected,
        (Some("cancelled"), None, Some(_)) => PairingOutcome::Cancelled,
        (Some("expired"), None, Some(_)) => PairingOutcome::Expired,
        _ => return Err(StoreError::Integrity),
    };
    Ok(PairingRecord {
        challenge: c,
        outcome,
        recorded_ms: at.map(uint).transpose()?,
    })
}
async fn pairing_decide(
    tx: &mut Transaction<'_, Sqlite>,
    owner: &str,
    c: &PairingChallenge,
    outcome: &PairingOutcome,
    actor: &str,
    evidence: [u8; 32],
    now: u64,
) -> Result<()> {
    let (state, epoch) = match outcome {
        PairingOutcome::Confirmed(k) => ("confirmed", Some(int(k.epoch)?)),
        PairingOutcome::Rejected => ("rejected", None),
        PairingOutcome::Cancelled => ("cancelled", None),
        PairingOutcome::Expired => ("expired", None),
        PairingOutcome::Pending => return Err(StoreError::NodeTransition),
    };
    sqlx::query("INSERT INTO node_pairing_decision VALUES(?,?,?,?,?,?,?,?)")
        .bind(owner)
        .bind(&c.id)
        .bind(&c.node_id)
        .bind(epoch)
        .bind(state)
        .bind(actor)
        .bind(evidence.as_slice())
        .bind(int(now)?)
        .execute(&mut **tx)
        .await?;
    Ok(())
}
impl Instance {
    /// Store a host-created high-entropy challenge hash. Code generation,
    /// constant-time verification and certificate issuance remain external.
    pub async fn begin_node_pairing(&mut self, uid: u32, c: &PairingChallenge) -> Result<()> {
        if !challenge_ok(c) {
            return Err(StoreError::NodeTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Global).await?;
        sqlx::query("INSERT INTO node_pairing_challenge VALUES(?,?,?,?,?,?,?,?)")
            .bind(&owner)
            .bind(&c.id)
            .bind(&c.node_id)
            .bind(int(c.expected_epoch)?)
            .bind(c.spki_hash.as_slice())
            .bind(c.challenge_hash.as_slice())
            .bind(int(c.created_ms)?)
            .bind(int(c.expires_ms)?)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }
    pub async fn read_node_pairing(&self, uid: u32, id: &str) -> Result<PairingRecord> {
        if !valid_id(id) {
            return Err(StoreError::NodeTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Global).await?;
        let out = pairing_on(&mut tx, &owner, id).await?;
        tx.commit().await?;
        Ok(out)
    }
    /// Single terminal decision. Exact fingerprint and challenge plus host
    /// verified OOB review are mandatory for the epoch+receipt transaction.
    /// A mismatch consumes the challenge; expiry does not create an epoch.
    pub async fn complete_node_pairing(
        &mut self,
        uid: u32,
        c: &PairingChallenge,
        review: &PairingReview,
        now: u64,
        cert_expires_ms: u64,
    ) -> Result<PairingOutcome> {
        if !challenge_ok(c)
            || now < c.created_ms
            || !valid_id(&review.actor_ref)
            || !valid_hash(&review.evidence_hash)
        {
            return Err(StoreError::NodeTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Global).await?;
        let current = pairing_on(&mut tx, &owner, &c.id).await?;
        if current.challenge != *c || current.outcome != PairingOutcome::Pending {
            return Err(StoreError::NodeTransition);
        }
        let outcome = if now >= c.expires_ms {
            PairingOutcome::Expired
        } else if !review.verified_out_of_band
            || review.presented_spki != c.spki_hash
            || review.presented_challenge != c.challenge_hash
        {
            PairingOutcome::Rejected
        } else {
            if cert_expires_ms <= now {
                return Err(StoreError::NodeTransition);
            }
            let epoch = c
                .expected_epoch
                .checked_add(1)
                .ok_or(StoreError::IntegerRange)?;
            sqlx::query("INSERT INTO node_identity_epoch(owner_id,node_id,epoch,spki_hash,review_ref,paired_ms,expires_ms) VALUES(?,?,?,?,?,?,?)")
                .bind(&owner).bind(&c.node_id).bind(int(epoch)?).bind(c.spki_hash.as_slice()).bind(&review.actor_ref).bind(int(now)?).bind(int(cert_expires_ms)?).execute(&mut *tx).await?;
            PairingOutcome::Confirmed(NodeKey {
                id: c.node_id.clone(),
                epoch,
            })
        };
        pairing_decide(
            &mut tx,
            &owner,
            c,
            &outcome,
            &review.actor_ref,
            review.evidence_hash,
            now,
        )
        .await?;
        tx.commit().await?;
        Ok(outcome)
    }
    pub async fn cancel_node_pairing(
        &mut self,
        uid: u32,
        c: &PairingChallenge,
        actor: &str,
        evidence: [u8; 32],
        now: u64,
    ) -> Result<()> {
        if !challenge_ok(c) || !valid_id(actor) || !valid_hash(&evidence) {
            return Err(StoreError::NodeTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Global).await?;
        let current = pairing_on(&mut tx, &owner, &c.id).await?;
        if current.challenge != *c || current.outcome != PairingOutcome::Pending {
            return Err(StoreError::NodeTransition);
        }
        pairing_decide(
            &mut tx,
            &owner,
            c,
            &PairingOutcome::Cancelled,
            actor,
            evidence,
            now,
        )
        .await?;
        tx.commit().await?;
        Ok(())
    }
}
fn draft_ok(d: &RemoteWorkspaceGrantDraft, now: u64) -> bool {
    valid_id(&d.id)
        && valid_id(&d.actor_ref)
        && valid_hash(&d.channel_hash)
        && valid_hash(&d.approval_hash)
        && (1..=65536).contains(&d.max_calls)
        && d.max_bytes > 0
        && ttl(now, d.expires_ms)
}
fn grant_digest(
    owner: &str,
    p: &ProjectId,
    s: &SnapshotDraft,
    root: &WorkspaceRootFence,
    o: &WorkspaceReceiveOffer,
    d: &RemoteWorkspaceGrantDraft,
    now: u64,
    spki: [u8; 32],
) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(b"rust-ai/remote-workspace-grant/v1");
    for t in [
        owner,
        p.as_str(),
        s.workspace.as_str(),
        s.revision.as_str(),
        s.id.as_str(),
        s.node.id.as_str(),
        s.work_ref.as_str(),
        root.root_id.as_str(),
        d.id.as_str(),
        d.direction.name(),
        d.actor_ref.as_str(),
    ] {
        field(&mut h, t);
    }
    for n in [
        s.node.epoch,
        s.bytes,
        s.acquired_ms,
        s.expires_ms,
        root.revision,
        o.manifest_bytes,
        u64::from(d.max_calls),
        d.max_bytes,
        now,
        d.expires_ms,
    ] {
        h.update(n.to_be_bytes());
    }
    for v in [
        s.policy_hash,
        root.identity_hash,
        root.policy_hash,
        o.plan.digest,
        o.plan.snapshot.manifest_hash,
        spki,
        d.channel_hash,
        d.approval_hash,
    ] {
        h.update(v);
    }
    h.finalize().into()
}
fn claim_ok(c: &RemoteWorkspaceClaim) -> bool {
    c.sequence > 0
        && c.ordinal <= 4096
        && c.index <= 65535
        && valid_hash(&c.chunk_hash)
        && c.bytes > 0
        && c.bytes <= 1024 * 1024
}
async fn grant_on(
    tx: &mut Transaction<'_, Sqlite>,
    owner: &str,
    id: &str,
) -> Result<(RemoteWorkspaceGrant, [u8; 32], Option<u64>)> {
    let row=sqlx::query("SELECT g.*,n.spki_hash,x.recorded_ms AS revoked FROM remote_workspace_grant g JOIN node_identity_epoch n ON n.owner_id=g.owner_id AND n.node_id=g.node_id AND n.epoch=g.epoch LEFT JOIN remote_workspace_grant_revoke x USING(owner_id,grant_id) WHERE g.owner_id=? AND g.grant_id=?")
        .bind(owner).bind(id).fetch_optional(&mut **tx).await?.ok_or(StoreError::NodeTransition)?;
    let draft = RemoteWorkspaceGrantDraft {
        id: id.into(),
        direction: RemoteWorkspaceDirection::parse(&row.try_get::<String, _>("direction")?)?,
        channel_hash: decode_hash(row.try_get("channel_hash")?)?,
        approval_hash: decode_hash(row.try_get("approval_hash")?)?,
        actor_ref: row.try_get("actor_ref")?,
        max_calls: u32::try_from(row.try_get::<i64, _>("max_calls")?)
            .map_err(|_| StoreError::Integrity)?,
        max_bytes: uint(row.try_get("max_bytes")?)?,
        expires_ms: uint(row.try_get("expires_ms")?)?,
    };
    let g = RemoteWorkspaceGrant {
        draft,
        project: ProjectId::parse(&row.try_get::<String, _>("project_id")?)
            .map_err(|_| StoreError::Integrity)?,
        snapshot_id: row.try_get("snapshot_id")?,
        node: NodeKey {
            id: row.try_get("node_id")?,
            epoch: uint(row.try_get("epoch")?)?,
        },
        plan_hash: decode_hash(row.try_get("plan_hash")?)?,
        manifest_bytes: uint(row.try_get("manifest_bytes")?)?,
        issued_ms: uint(row.try_get("issued_ms")?)?,
        digest: decode_hash(row.try_get("grant_hash")?)?,
    };
    let revoked: Option<i64> = row.try_get("revoked")?;
    Ok((
        g,
        decode_hash(row.try_get("spki_hash")?)?,
        revoked.map(uint).transpose()?,
    ))
}
async fn live_on(
    tx: &mut Transaction<'_, Sqlite>,
    owner: &str,
    g: &RemoteWorkspaceGrant,
    peer: &RemoteWorkspacePeer,
    now: u64,
) -> Result<()> {
    let (stored, spki, revoked) = grant_on(tx, owner, &g.draft.id).await?;
    if &stored != g
        || peer.node != g.node
        || peer.spki_hash != spki
        || peer.channel_hash != g.draft.channel_hash
        || revoked.is_some()
        || now < g.issued_ms
        || now >= g.draft.expires_ms
    {
        return Err(StoreError::NodeTransition);
    }
    let n: i64 = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM remote_workspace_grant_live WHERE owner_id=? AND grant_id=?)",
    )
    .bind(owner)
    .bind(&g.draft.id)
    .fetch_one(&mut **tx)
    .await?;
    if n != 1 {
        return Err(StoreError::NodeTransition);
    }
    Ok(())
}
async fn claim_on(
    tx: &mut Transaction<'_, Sqlite>,
    owner: &str,
    g: &RemoteWorkspaceGrant,
    c: &RemoteWorkspaceClaim,
    now: u64,
    unresolved: bool,
) -> Result<()> {
    if !claim_ok(c) {
        return Err(StoreError::NodeTransition);
    }
    let n:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM remote_workspace_claim c LEFT JOIN remote_workspace_claim_end e USING(owner_id,grant_id,sequence) WHERE c.owner_id=?1 AND c.grant_id=?2 AND c.sequence=?3 AND c.ordinal=?4 AND c.chunk_no=?5 AND c.chunk_hash=?6 AND c.bytes=?7 AND c.recorded_ms<=?8 AND (?9=0 OR e.sequence IS NULL))")
        .bind(owner).bind(&g.draft.id).bind(int(c.sequence)?).bind(int(c.ordinal)?).bind(int(c.index)?).bind(c.chunk_hash.as_slice()).bind(int(c.bytes)?).bind(int(now)?).bind(i64::from(unresolved)).fetch_one(&mut **tx).await?;
    if n != 1 {
        return Err(StoreError::NodeTransition);
    }
    Ok(())
}
impl Instance {
    /// Bind one reviewed host grant to the exact v38 plan, snapshot, paired
    /// node epoch, direction, approval, budget and channel. Legacy identity
    /// metadata cannot issue a managed grant. No actual TLS grant minted.
    pub async fn issue_remote_workspace_grant(
        &mut self,
        uid: u32,
        p: &ProjectId,
        s: &SnapshotDraft,
        root: &WorkspaceRootFence,
        limits: WorkspaceReceiveLimits,
        plan: [u8; 32],
        d: &RemoteWorkspaceGrantDraft,
        now: u64,
    ) -> Result<RemoteWorkspaceGrant> {
        if !draft_ok(d, now) || !valid_hash(&plan) {
            return Err(StoreError::NodeTransition);
        }
        let offer = self
            .describe_workspace_receive(uid, p, s, root, limits, plan, now)
            .await?;
        let mut tx = self.pool.begin().await?;
        let owner =
            crate::workspace_manifest::root_on(&mut tx, uid, p, &s.workspace, root, now).await?;
        let spki:Vec<u8>=sqlx::query_scalar("SELECT spki_hash FROM node_identity_epoch WHERE owner_id=? AND node_id=? AND epoch=? AND revoked_ms IS NULL")
            .bind(&owner).bind(&s.node.id).bind(int(s.node.epoch)?).fetch_optional(&mut *tx).await?.ok_or(StoreError::NodeTransition)?;
        let digest = grant_digest(&owner, p, s, root, &offer, d, now, decode_hash(spki)?);
        sqlx::query("INSERT INTO remote_workspace_grant VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)")
            .bind(&owner)
            .bind(&d.id)
            .bind(p.as_str())
            .bind(&s.id)
            .bind(&s.node.id)
            .bind(int(s.node.epoch)?)
            .bind(d.direction.name())
            .bind(d.channel_hash.as_slice())
            .bind(plan.as_slice())
            .bind(int(offer.manifest_bytes)?)
            .bind(d.approval_hash.as_slice())
            .bind(&d.actor_ref)
            .bind(digest.as_slice())
            .bind(i64::from(d.max_calls))
            .bind(int(d.max_bytes)?)
            .bind(int(now)?)
            .bind(int(d.expires_ms)?)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(RemoteWorkspaceGrant {
            draft: d.clone(),
            project: p.clone(),
            snapshot_id: s.id.clone(),
            node: s.node.clone(),
            plan_hash: plan,
            manifest_bytes: offer.manifest_bytes,
            issued_ms: now,
            digest,
        })
    }
    /// Reserve exact slot and byte budget BEFORE an effect. One unresolved
    /// claim at a time; replay, duplicate slot and out-of-scope requests fail.
    /// This does not authenticate peer or perform any transfer.
    pub async fn claim_remote_workspace(
        &mut self,
        uid: u32,
        g: &RemoteWorkspaceGrant,
        peer: &RemoteWorkspacePeer,
        c: &RemoteWorkspaceClaim,
        now: u64,
    ) -> Result<()> {
        if !claim_ok(c) {
            return Err(StoreError::NodeTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Project(g.project.clone())).await?;
        live_on(&mut tx, &owner, g, peer, now).await?;
        sqlx::query("INSERT INTO remote_workspace_claim VALUES(?,?,?,?,?,?,?,?)")
            .bind(&owner)
            .bind(&g.draft.id)
            .bind(int(c.sequence)?)
            .bind(int(c.ordinal)?)
            .bind(int(c.index)?)
            .bind(c.chunk_hash.as_slice())
            .bind(int(c.bytes)?)
            .bind(int(now)?)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }
    /// Revalidate exact pending claim after local read or before staging.
    pub async fn validate_remote_workspace_claim(
        &self,
        uid: u32,
        g: &RemoteWorkspaceGrant,
        peer: &RemoteWorkspacePeer,
        c: &RemoteWorkspaceClaim,
        now: u64,
    ) -> Result<()> {
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Project(g.project.clone())).await?;
        live_on(&mut tx, &owner, g, peer, now).await?;
        claim_on(&mut tx, &owner, g, c, now, true).await?;
        tx.commit().await?;
        Ok(())
    }
    /// Local owner can revoke even after project retirement or node loss.
    /// Existing unresolved claims and snapshot/resource leases remain held.
    pub async fn revoke_remote_workspace_grant(
        &mut self,
        uid: u32,
        g: &RemoteWorkspaceGrant,
        evidence: [u8; 32],
        now: u64,
    ) -> Result<()> {
        if !valid_hash(&evidence) {
            return Err(StoreError::NodeTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Global).await?;
        if grant_on(&mut tx, &owner, &g.draft.id).await?.0 != *g {
            return Err(StoreError::NodeTransition);
        }
        sqlx::query("INSERT INTO remote_workspace_grant_revoke VALUES(?,?,?,?)")
            .bind(&owner)
            .bind(&g.draft.id)
            .bind(evidence.as_slice())
            .bind(int(now)?)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }
    /// Explicit local stop/effect reconciliation. A timeout is not evidence.
    /// Stage completion additionally requires the exact v38 chunk journal.
    /// Historical completion is not a new authorization or v25 remote proof.
    pub async fn reconcile_remote_workspace_claim(
        &mut self,
        uid: u32,
        g: &RemoteWorkspaceGrant,
        c: &RemoteWorkspaceClaim,
        outcome: RemoteWorkspaceClaimOutcome,
        evidence: [u8; 32],
        now: u64,
    ) -> Result<()> {
        if !valid_hash(&evidence) {
            return Err(StoreError::NodeTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Global).await?;
        if grant_on(&mut tx, &owner, &g.draft.id).await?.0 != *g {
            return Err(StoreError::NodeTransition);
        }
        claim_on(&mut tx, &owner, g, c, now, true).await?;
        sqlx::query("INSERT INTO remote_workspace_claim_end VALUES(?,?,?,?,?,?)")
            .bind(&owner)
            .bind(&g.draft.id)
            .bind(int(c.sequence)?)
            .bind(outcome.name())
            .bind(evidence.as_slice())
            .bind(int(now)?)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }
    /// Recover exact grant and pending claim from retained metadata even
    /// after revocation/expiry. No credential, provider account or raw token.
    pub async fn remote_workspace_grant_status(
        &self,
        uid: u32,
        id: &str,
        now: u64,
    ) -> Result<RemoteWorkspaceGrantStatus> {
        if !valid_id(id) {
            return Err(StoreError::NodeTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Global).await?;
        let (g, _, revoked_ms) = grant_on(&mut tx, &owner, id).await?;
        let (calls,bytes,max_at):(i64,i64,Option<i64>)=sqlx::query_as("SELECT count(*),coalesce(sum(bytes),0),max(recorded_ms) FROM remote_workspace_claim WHERE owner_id=? AND grant_id=?").bind(&owner).bind(id).fetch_one(&mut *tx).await?;
        let at = int(now)?;
        let last_end:Option<i64>=sqlx::query_scalar("SELECT max(recorded_ms) FROM remote_workspace_claim_end WHERE owner_id=? AND grant_id=?").bind(&owner).bind(id).fetch_one(&mut *tx).await?;
        if now < g.issued_ms
            || revoked_ms.is_some_and(|v| v > now)
            || max_at.is_some_and(|v| v > at)
            || last_end.is_some_and(|v| v > at)
        {
            return Err(StoreError::NodeTransition);
        }
        let pending:Vec<(i64,i64,i64,Vec<u8>,i64)>=sqlx::query_as("SELECT c.sequence,c.ordinal,c.chunk_no,c.chunk_hash,c.bytes FROM remote_workspace_claim c LEFT JOIN remote_workspace_claim_end e USING(owner_id,grant_id,sequence) WHERE c.owner_id=? AND c.grant_id=? AND e.sequence IS NULL ORDER BY c.sequence LIMIT 2").bind(&owner).bind(id).fetch_all(&mut *tx).await?;
        if pending.len() > 1 {
            return Err(StoreError::Integrity);
        }
        let unresolved =
            if let Some((seq, ordinal, index, hash, bytes)) = pending.into_iter().next() {
                Some(RemoteWorkspaceClaim {
                    sequence: uint(seq)?,
                    ordinal: uint(ordinal)?,
                    index: uint(index)?,
                    chunk_hash: decode_hash(hash)?,
                    bytes: uint(bytes)?,
                })
            } else {
                None
            };
        let live:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM remote_workspace_grant_live WHERE owner_id=? AND grant_id=?)").bind(&owner).bind(id).fetch_one(&mut *tx).await?;
        let used_calls = uint(calls)?;
        let used_bytes = uint(bytes)?;
        let usable = live == 1
            && now < g.draft.expires_ms
            && unresolved.is_none()
            && used_calls < u64::from(g.draft.max_calls)
            && used_bytes < g.draft.max_bytes;
        tx.commit().await?;
        Ok(RemoteWorkspaceGrantStatus {
            grant: g,
            usable,
            revoked_ms,
            used_calls,
            used_bytes,
            unresolved,
        })
    }
    /// Read one exact local export slot for a pending claim. The actual
    /// network sender must recheck authority before sending any bytes.
    pub async fn read_claimed_workspace_chunk(
        &self,
        uid: u32,
        g: &RemoteWorkspaceGrant,
        peer: &RemoteWorkspacePeer,
        c: &RemoteWorkspaceClaim,
        s: &SnapshotDraft,
        root: &WorkspaceRootFence,
        limits: WorkspaceReceiveLimits,
        now: u64,
    ) -> Result<ReceiveChunk> {
        if g.draft.direction != RemoteWorkspaceDirection::Export
            || g.snapshot_id != s.id
            || g.node != s.node
        {
            return Err(StoreError::NodeTransition);
        }
        self.validate_remote_workspace_claim(uid, g, peer, c, now)
            .await?;
        let chunk = if c.ordinal == 0 {
            self.read_workspace_receive_manifest_chunk(
                uid,
                &g.project,
                s,
                root,
                limits,
                g.plan_hash,
                c.index,
                now,
            )
            .await?
        } else {
            self.read_workspace_receive_chunk(
                uid,
                &g.project,
                s,
                root,
                limits,
                g.plan_hash,
                c.ordinal,
                c.index,
                now,
            )
            .await?
        };
        if chunk.hash != c.chunk_hash || chunk.bytes().len() as u64 != c.bytes {
            return Err(StoreError::NodeTransition);
        }
        self.validate_remote_workspace_claim(uid, g, peer, c, now)
            .await?;
        Ok(chunk)
    }
    /// Stage only a claimed file slot. CAS+journal commit is separate from
    /// claim reconciliation; after a crash inspect the exact journal rather
    /// than automatically replaying a pending remote claim.
    pub async fn stage_claimed_workspace_chunk(
        &mut self,
        uid: u32,
        g: &RemoteWorkspaceGrant,
        peer: &RemoteWorkspacePeer,
        c: &RemoteWorkspaceClaim,
        s: &SnapshotDraft,
        root: &WorkspaceRootFence,
        limits: WorkspaceReceiveLimits,
        bytes: &[u8],
        now: u64,
        cas_limits: CasPhysicalLimits,
    ) -> Result<bool> {
        if g.draft.direction != RemoteWorkspaceDirection::Stage
            || g.snapshot_id != s.id
            || g.node != s.node
            || c.ordinal == 0
            || bytes.len() as u64 != c.bytes
        {
            return Err(StoreError::NodeTransition);
        }
        self.validate_remote_workspace_claim(uid, g, peer, c, now)
            .await?;
        let out = self
            .stage_workspace_receive_chunk(
                uid,
                &g.project,
                s,
                root,
                limits,
                g.plan_hash,
                c.ordinal,
                c.index,
                c.chunk_hash,
                bytes,
                now,
                cas_limits,
            )
            .await?;
        self.validate_remote_workspace_claim(uid, g, peer, c, now)
            .await?;
        Ok(out)
    }
}
