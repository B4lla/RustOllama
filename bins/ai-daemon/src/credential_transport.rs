//! Principal-local bridge. Serialize publication and revocation under the
//! same authority and coordinator locks; no worker-provided Live or grant.
use ai_ipc::credential_result::{Action, Binding, Error as WireError, ResultMetadata, Sender};
use ai_node_agent::control::{self, Coordinator, Session};
use ai_provider_gateway::{
    credential_broker::{Grant, Hash, GitAction, Live, Node, Operation, host, remote_result::PendingReceipt},
    credential_vault::OsStore,
};
use sha2::{Digest, Sha256};
#[derive(Debug)]
pub enum Error { Scope, Clock, Expired, Control(control::Error), Authority(host::Error), Wire(WireError) }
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
fn remaining(control: &mut Coordinator, session: Session, now: u64) -> Result<u64, Error> {
    control.tick(now).map_err(Error::Control)?;
    control.credential_session_deadline(session).map_err(Error::Control)?
        .checked_sub(now).filter(|n| *n > 0).ok_or(Error::Expired)
}
/// TLS handshake occurs outside the locks. Other Live facts come only from
/// trusted host registries, held stable until the bounded send completes.
/// Monotonic control and wall journal clocks are independently sampled.
/// Receipt is consumed even on a failed or ambiguous send: no retry.
pub async fn publish<B: OsStore>(
    authority: &mut host::Service<B>, control: &mut Coordinator, session: Session,
    coordinator_pin: Hash, grant: Grant, receipt: PendingReceipt, mut live: Live,
    channel: Sender, clock: &impl host::Clock,
    mut control_now: impl FnMut() -> Result<u64, Error>,
) -> Result<(), Error> {
    check_session(session, grant.audience)?;
    if live.access.node != grant.audience || !receipt.matches_grant(&grant)
        || channel.binding() != binding(&grant, coordinator_pin, &live.access.operation) {
        return Err(Error::Scope);
    }
    remaining(control, session, control_now()?)?;
    // Only these two facts are derived here. Job, target, credential and
    // cost authorization remain independently supplied by the host.
    live.authenticated_peer = true;
    live.node_online = true;
    let absolute = receipt.publication_deadline_ms().min(grant.expires_ms)
        .min(live.valid_until_ms).min(live.access.job.deadline_ms);
    let now = clock.now_ms().map_err(Error::Authority)?;
    let payload = authority.publish(now, receipt, grant.audience, &live).await.map_err(Error::Authority)?;
    let result = ResultMetadata::from_broker(&payload).map_err(Error::Wire)?;
    let control_left = remaining(control, session, control_now()?)?;
    let fresh = clock.now_ms().map_err(Error::Authority)?;
    if fresh < now { return Err(Error::Clock); }
    let wall_left = absolute.checked_sub(fresh).filter(|n| *n > 0).ok_or(Error::Expired)?;
    channel.send(result, control_left.min(wall_left)).await.map_err(Error::Wire)
}
/// Explicit peer revocation, including an offline current epoch. Stable
/// node ID to certificate mapping must be authenticated by the host.
pub async fn revoke_peer<B: OsStore>(
    authority: &mut host::Service<B>, control: &mut Coordinator,
    node: Node, session: Session, clock: &impl host::Clock,
) -> Result<Vec<Grant>, Error> {
    check_session(session, node)?;
    control.credential_session_matches(session).map_err(Error::Control)?;
    let now = clock.now_ms().map_err(Error::Authority)?;
    let control_result = control.revoke(session.peer);
    let grants = authority.revoke_node(now, node.id).await.map_err(Error::Authority)?;
    control_result.map_err(Error::Control)?;
    Ok(grants)
}
