//! Principal-local bridge. Serialize publication and revocation under the
//! same authority and coordinator locks; no worker-provided Live or grant.
use ai_ipc::credential_result::{Action, Binding, Error as WireError, ResultMetadata, Sender};
use ai_node_agent::{control::{self, Coordinator, Session}, credential_pairing::{self, Registry}};
use ai_provider_gateway::{
    credential_broker::{Grant, Hash, GitAction, Live, Node, Operation, host, remote_result::PendingReceipt},
    credential_vault::OsStore,
};
use sha2::{Digest, Sha256};
#[derive(Debug)]
pub enum Error { Scope, Clock, Expired, Control(control::Error), Pairing(credential_pairing::Error), Authority(host::Error), Wire(WireError) }
fn action(op: &Operation) -> Action {
    match op {
        Operation::Git(op) => match op.action {
            GitAction::Clone => Action::GitClone, GitAction::Fetch => Action::GitFetch,
            GitAction::PullRequestRead => Action::GitPullRequestRead, GitAction::Push => Action::GitPush,
        },
        Operation::Native(_) => Action::NativeProvider,
        Operation::Connector(_) => Action::ConnectorRead,
    }
}
/// Non-bearer tag for independently reviewed control orchestration.
pub fn binding(grant: &Grant, coordinator_pin: Hash, op: &Operation) -> Binding {
    let mut h = Sha256::new();
    h.update(b"rustollama.credential.result.grant.v1");
    h.update(grant.broker_epoch); h.update(grant.incarnation.to_be_bytes());
    h.update(grant.id.to_be_bytes()); h.update(grant.nonce);
    h.update(grant.audience.id); h.update(grant.audience.epoch.to_be_bytes());
    h.update(grant.audience.certificate_spki); h.update(grant.expires_ms.to_be_bytes());
    Binding { coordinator_pin, worker_pin: grant.audience.certificate_spki,
        correlation: h.finalize().into(), action: action(op) }
}
fn check_session(session: Session, node: Node) -> Result<(), Error> {
    if node.id == [0; 32] || node.certificate_spki == [0; 32] || node.epoch == 0
        || session.peer != node.certificate_spki || session.epoch != node.epoch {
        return Err(Error::Scope);
    }
    Ok(())
}
fn remaining(registry: &Registry, control: &mut Coordinator, node: Node, session: Session, now: u64) -> Result<u64, Error> {
    check_session(session, node)?;
    control.tick(now).map_err(Error::Control)?;
    let verified = registry.verified_deadline(node.id, session, now).map_err(Error::Pairing)?;
    let ordinary = control.credential_session_deadline(session).map_err(Error::Control)?;
    verified.min(ordinary).checked_sub(now).filter(|n| *n > 0).ok_or(Error::Expired)
}

/// Reusable host gate for review, issue, redemption and publication.
/// Other Live facts remain independent; clear identity facts on failure.
pub fn authenticate_live(registry: &Registry, control: &mut Coordinator, session: Session,
    live: &mut Live, control_now: u64) -> Result<u64, Error> {
    live.authenticated_peer = false;
    live.node_online = false;
    let left = remaining(registry, control, live.access.node, session, control_now)?;
    live.authenticated_peer = true;
    live.node_online = true;
    Ok(left)
}
/// TLS handshake occurs outside the locks. Other Live facts come only from
/// trusted host registries, held stable until the bounded send completes.
/// Monotonic control and wall journal clocks are independently sampled.
/// Receipt is consumed even on a failed or ambiguous send: no retry.
pub async fn publish<B: OsStore>(
    authority: &mut host::Service<B>, registry: &Registry, control: &mut Coordinator, session: Session,
    grant: Grant, receipt: PendingReceipt, mut live: Live,
    channel: Sender, clock: &impl host::Clock,
    mut control_now: impl FnMut() -> Result<u64, Error>,
) -> Result<(), Error> {
    check_session(session, grant.audience)?;
    if live.access.node != grant.audience || !receipt.matches_grant(&grant)
        || channel.binding() != binding(&grant, registry.coordinator_pin(), &live.access.operation) {
        return Err(Error::Scope);
    }
    authenticate_live(registry, control, session, &mut live, control_now()?)?;
    let absolute = receipt.publication_deadline_ms().min(grant.expires_ms)
        .min(live.valid_until_ms).min(live.access.job.deadline_ms);
    let now = clock.now_ms().map_err(Error::Authority)?;
    let payload = authority.publish(now, receipt, grant.audience, &live).await.map_err(Error::Authority)?;
    let result = ResultMetadata::from_broker(&payload).map_err(Error::Wire)?;
    let control_left = remaining(registry, control, grant.audience, session, control_now()?)?;
    let fresh = clock.now_ms().map_err(Error::Authority)?;
    if fresh < now { return Err(Error::Clock); }
    let wall_left = absolute.checked_sub(fresh).filter(|n| *n > 0).ok_or(Error::Expired)?;
    channel.send(result, control_left.min(wall_left)).await.map_err(Error::Wire)
}
/// Durable identity revocation precedes both control and broker changes.
/// Hold the same locks as publication. Revoked is not proof of effect cleanup.
pub async fn revoke_peer<B: OsStore>(
    authority: &mut host::Service<B>, registry: &mut Registry, control: &mut Coordinator,
    node: Hash, pin: Hash, confirmed: bool, clock: &impl host::Clock,
) -> Result<Vec<Grant>, Error> {
    registry.begin_revoke(node, pin, confirmed).map_err(Error::Pairing)?;
    let control_result = match control.health(pin) {
        None | Some(control::Health::Revoked) => Ok(()),
        Some(_) => control.revoke(pin),
    };
    let now = clock.now_ms().map_err(Error::Authority)?;
    let grants = authority.revoke_node(now, node).await.map_err(Error::Authority)?;
    control_result.map_err(Error::Control)?;
    registry.finish_revoke(node, pin).map_err(Error::Pairing)?;
    Ok(grants)
}

/// Drain persisted revocation intents before enabling dispatch.
pub async fn recover_revocations<B: OsStore>(
    authority: &mut host::Service<B>, registry: &mut Registry, control: &mut Coordinator,
    clock: &impl host::Clock,
) -> Result<Vec<Grant>, Error> {
    let pending = registry.pending_revocations().map_err(Error::Pairing)?;
    let mut stopped = Vec::new();
    for identity in pending {
        stopped.extend(revoke_peer(authority, registry, control, identity.node, identity.pin, true, clock).await?);
    }
    Ok(stopped)
}
