//! Trusted in-process daemon integrations. Not an IPC endpoint.
#[cfg(feature = "credential-marketplace")]
pub mod credential_marketplace;

// Uses the same broker dependency as the credential integration.
#[cfg(feature = "credential-marketplace")]
pub mod operational_policy;

#[cfg(feature = "model-marketplace")]
pub mod model_marketplace;
