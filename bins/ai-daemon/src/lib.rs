//! Trusted in-process daemon integrations. Not an IPC endpoint.
#[cfg(feature = "credential-marketplace")]
pub mod credential_marketplace;

// Uses the same broker dependency as the credential integration.
#[cfg(feature = "credential-marketplace")]
pub mod operational_policy;

#[cfg(feature = "model-marketplace")]
pub mod model_marketplace;

#[cfg(all(target_os = "linux",any(feature = "model-marketplace",feature = "credential-marketplace")))]
pub mod catalog_cache;

#[cfg(all(target_os = "linux",feature = "marketplace-sync-lab"))]
pub mod catalog_sync;

#[cfg(feature = "credential-marketplace")]
pub mod connector_installation;

#[cfg(feature = "marketplace-custody-lab")]
pub mod connector_custody;

#[cfg(feature = "marketplace-mcp-lab")]
pub mod connector_lifecycle;

#[cfg(feature = "marketplace-provider-lab")]
pub mod provider_connectors;

#[cfg(feature = "agent-settings-lab")]
pub mod agent_settings;
