//! Host-only scoped credential consumer. No private material enters IPC,
//! logs, provider dispatch or filesystem artifacts.
use ai_provider_gateway::credential_vault::{
    BackendError, tls_keys::{KeyId, KeyMaterial, TlsKeyStore},
};
use ai_runtime_llamacpp::rpc_mtls::{self, Admission, Client, Server, TrustReview, Tunnel};
use tokio::net::TcpListener;

#[derive(Debug)]
pub enum Error {
    Store(BackendError),
    Transport(rpc_mtls::Error),
    Binding,
}

pub struct Certificates {
    pub roots: Vec<Vec<u8>>,
    pub chain: Vec<Vec<u8>>,
}

pub fn key_id(review: TrustReview) -> Result<KeyId, Error> {
    KeyId::new(review.key_locator()).map_err(Error::Store)
}

/// Explicit provisioning by trusted host only; no key generation or CA issuance.
pub fn provision_client(
    store: &mut impl TlsKeyStore, review: TrustReview, certificates: Certificates,
    key: &KeyMaterial, server_name: String,
) -> Result<(), Error> {
    key.with_pkcs8(|bytes| Client::from_review(
        review, certificates.roots, certificates.chain, bytes, server_name,
    )).map_err(Error::Transport)?;
    store.create(key_id(review)?, key).map_err(Error::Store)
}
pub fn provision_server(
    store: &mut impl TlsKeyStore, review: TrustReview, certificates: Certificates,
    key: &KeyMaterial,
) -> Result<(), Error> {
    key.with_pkcs8(|bytes| Server::from_review(
        review, certificates.roots, certificates.chain, bytes,
    )).map_err(Error::Transport)?;
    store.create(key_id(review)?, key).map_err(Error::Store)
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
