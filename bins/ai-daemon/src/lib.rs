//! Host adapters used by the local daemon and its integration tests.
#[cfg(target_os = "linux")]
pub mod agent_catalog;
#[cfg(target_os = "linux")]
pub mod delegation_worker;
#[cfg(target_os = "linux")]
pub mod inference_worker;

#[cfg(all(target_os = "linux", feature = "claude-session-lab"))]
pub mod claude_service;

#[cfg(all(target_os = "linux", feature = "credential-marketplace"))]
pub mod credential_marketplace;

#[cfg(all(target_os = "linux", feature = "rpc-transport-host"))]
pub mod inference_transport;
#[cfg(all(target_os = "linux", feature = "rpc-transport-host"))]
pub mod inference_stop;
