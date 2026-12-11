//! Host-only scoped credential consumer. No private material enters IPC,
//! logs, provider dispatch or filesystem artifacts.
use ai_provider_gateway::credential_vault::{
    BackendError, tls_keys::{KeyId, KeyMaterial, TlsKeyStore},
};
use ai_runtime_llamacpp::rpc_mtls::{self, Admission, Client, Server, TrustReview, Tunnel};
use tokio::net::TcpListener;
use crate::transport::{self, TransportHost};
use ai_runtime_llamacpp::rpc_route_ledger::Custody;

#[derive(Debug)]
pub enum Error {
    Store(BackendError),
    Transport(rpc_mtls::Error),
    Binding,
    Host(transport::Error),
    Uncertain,
}

#[derive(Clone)]
pub struct Certificates {
    pub roots: Vec<Vec<u8>>,
    pub chain: Vec<Vec<u8>>,
}

pub fn key_id(review: TrustReview) -> Result<KeyId, Error> {
    KeyId::new(review.key_locator()).map_err(Error::Store)
}

/// Explicit provisioning by trusted host only; no key generation or CA issuance.
pub fn provision_client(
    host: &mut TransportHost, now: u64,
    store: &mut impl TlsKeyStore, review: TrustReview, certificates: Certificates,
    key: &KeyMaterial, server_name: String,
) -> Result<(), Error> {
    key.with_pkcs8(|bytes| Client::from_review(
        review, certificates.roots.clone(), certificates.chain.clone(), bytes, server_name.clone(),
    )).map_err(Error::Transport)?;
    host.register_trust(review, now).map_err(Error::Host)?;
    let id = key_id(review)?;
    store.create(id, key).map_err(Error::Store)?;
    let observed = store.load(id).map_err(Error::Store)?;
    observed.with_pkcs8(|bytes| Client::from_review(
        review, certificates.roots, certificates.chain, bytes, server_name,
    )).map_err(Error::Transport)?;
    verify_readback(key, &observed)?;
    host.confirm_key_ready(review, now).map_err(Error::Host)
}
pub fn provision_server(
    host: &mut TransportHost, now: u64,
    store: &mut impl TlsKeyStore, review: TrustReview, certificates: Certificates,
    key: &KeyMaterial,
) -> Result<(), Error> {
    key.with_pkcs8(|bytes| Server::from_review(
        review, certificates.roots.clone(), certificates.chain.clone(), bytes,
    )).map_err(Error::Transport)?;
    host.register_trust(review, now).map_err(Error::Host)?;
    let id = key_id(review)?;
    store.create(id, key).map_err(Error::Store)?;
    let observed = store.load(id).map_err(Error::Store)?;
    observed.with_pkcs8(|bytes| Server::from_review(
        review, certificates.roots, certificates.chain, bytes,
    )).map_err(Error::Transport)?;
    verify_readback(key, &observed)?;
    host.confirm_key_ready(review, now).map_err(Error::Host)
}

fn verify_readback(expected: &KeyMaterial, observed: &KeyMaterial) -> Result<(), Error> {
    let matches = expected.with_pkcs8(|a| observed.with_pkcs8(|b| {
        a.len() == b.len()
            && a.iter().zip(b).fold(0u8, |d, (x, y)| d | (*x ^ *y)) == 0
    }));
    if matches { Ok(()) } else { Err(Error::Uncertain) }
}

/// Explicit one-shot delete, after retirement and positive cleanup. The
/// durable intent survives a failed OS operation or process crash.
pub fn delete_retired(
    host: &mut TransportHost, store: &mut impl TlsKeyStore, review: TrustReview,
) -> Result<(), Error> {
    host.begin_key_delete(review).map_err(Error::Host)?;
    let id = key_id(review)?;
    match store.delete(id) {
        Ok(()) | Err(BackendError::NotFound) => reconcile_deleted(host, store, review),
        Err(error) => Err(Error::Store(error)),
    }
}

/// Read-only reconciliation; never retry the deletion. NotFound must be
/// authoritative according to the OS store's contract.
pub fn reconcile_deleted(
    host: &mut TransportHost, store: &mut impl TlsKeyStore, review: TrustReview,
) -> Result<(), Error> {
    if !host.custody_inventory().map_err(Error::Host)?.iter()
        .any(|(r, state, retired)| *r == review && *retired && *state == Custody::Deleting)
    {
        return Err(Error::Binding);
    }
    match store.load(key_id(review)?) {
        Err(BackendError::NotFound) => host.confirm_key_deleted(review).map_err(Error::Host),
        Ok(material) => { drop(material); Err(Error::Uncertain) }
        Err(error) => Err(Error::Store(error)),
    }
}

/// Load only the admission's exact review; drop temporary bytes before await.
pub async fn connect(
    admission: Admission, store: &mut impl TlsKeyStore, certificates: Certificates,
    server_name: String,
) -> Result<Tunnel, Error> {
    let review = admission.trust_review().ok_or(Error::Binding)?;
    let key = store.load(key_id(review)?).map_err(Error::Store)?;
    let client = key.with_pkcs8(|bytes| Client::from_review(
        review, certificates.roots, certificates.chain, bytes, server_name,
    )).map_err(Error::Transport)?;
    drop(key);
    admission.connect_bound(&client).await.map_err(Error::Transport)
}

pub async fn accept(
    admission: Admission, store: &mut impl TlsKeyStore, certificates: Certificates,
    listener: TcpListener,
) -> Result<Tunnel, Error> {
    let review = admission.trust_review().ok_or(Error::Binding)?;
    let key = store.load(key_id(review)?).map_err(Error::Store)?;
    let server = key.with_pkcs8(|bytes| Server::from_review(
        review, certificates.roots, certificates.chain, bytes,
    )).map_err(Error::Transport)?;
    drop(key);
    admission.accept_bound(&server, listener).await.map_err(Error::Transport)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn readback_requires_exact_material() {
        let a = KeyMaterial::new(vec![1, 2]).unwrap_or_else(|_| panic!("fixture"));
        let b = KeyMaterial::new(vec![1, 2]).unwrap_or_else(|_| panic!("fixture"));
        let c = KeyMaterial::new(vec![1, 3]).unwrap_or_else(|_| panic!("fixture"));
        assert!(verify_readback(&a, &b).is_ok());
        assert!(matches!(verify_readback(&a, &c), Err(Error::Uncertain)));
    }
}
