//! Host adapters used by the local daemon and its integration tests.
#[cfg(target_os = "linux")]
pub mod agent_catalog;
#[cfg(target_os = "linux")]
pub mod delegation_worker;
#[cfg(target_os = "linux")]
pub mod inference_worker;

#[cfg(all(target_os = "linux", feature = "credential-result-host"))]
pub mod credential_transport;

#[cfg(all(feature = "rpc-transport-host", target_os = "linux"))]
pub mod inference_transport;

#[cfg(all(feature = "rpc-transport-host", target_os = "linux"))]
pub mod inference_stop;
